# 内嵌终端面板（F4 开合）的实现事实

用户动作：文件列表下方内嵌一个 shell，F4 开合；每标签页一份，启动目录＝该页当前目录；关闭只隐藏，
标签页/窗口销毁时才结束进程。相关文件全在 `crates/knowcraft/src/ui/terminal/`。

## 选型结论（为什么不是别的）

- 走 `vt100`（屏模型）+ `pty-process`（PTY）：纯 Rust、零系统库。VTE4 要系统 `libvte-2.91-gtk4`，
  而 Gentoo 官方 ebuild 把 gtk4 后端硬编码成 false，得自建 overlay。
- `alacritty_terminal` 的替代代价：它有选区与 damage 增量重绘，但**没有公开的喂字节入口**——
  解析器 `vte::ansi::Processor` 只在它自己的 `EventLoop` 线程里，接入必须实现
  `EventedReadWrite::register`（`unsafe fn`，要把 fd 注册进它的 `polling::Poller`）、
  `EventedPty::next_child_event`、`OnResize`、`EventListener` 四个 trait，多一层 130~220 行适配。
  `portable-pty` 换掉 `pty-process` 不会省掉这层适配，只是多几个依赖，无收益。

## 模块职责

| 文件 | 职责 |
| --- | --- |
| `pty.rs` | `Session::spawn(program, directory, rows, cols)`；会话事件 `SessionEvent::{Output, Exited(ExitReport)}`；`write`/`resize`/`hang_up`/`kill`/`poll` |
| `emulator.rs` | `vt100::Parser` 包装（`feed`/`resize`/`screen`/`screen_mut`）＋自己实现的终端查询应答 |
| `render.rs` | 单元格度量、主题取色与 ANSI 调色板、`View` 组装、`paint` 与 `cell_at` |
| `input.rs` | 按键→字节、粘贴（含 bracketed paste） |
| `selection.rs` | `GridPoint` / `Selection`（拖动区间、`contains`、取文本） |
| `pane.rs` | 控件、定时器、拖动/滚轮/剪贴板/IME、开合与高度、`attach_split`、`shutdown` |

## pty-process 用法要点

- `pty_process::blocking::open()` → `(Pty, Pts)`；`PtyCommand::new(program).spawn(pts)` **消费 pts**，
  自带 setsid 与控制终端，返回标准 `std::process::Child`，不需要自己写 `pre_exec`（crate `unsafe_code = deny`）。
- 读线程拿 `rustix::io::dup(&pty)` 复制一份 fd（共享同一 open file description），主线程继续用原句柄
  写入与 `resize`；`Pty` 实现了 `Read`/`Write`/`AsFd`。
- 子进程退出用独立的等待线程 `child.wait()` → `SessionEvent::Exited`，用 `ExitStatusExt` 区分退出码与信号。
- Linux 上子进程结束后读 master 会返回 `EIO`，读线程按此收尾。
- 结束序列：向进程组发 `SIGHUP`（`rustix::process::kill_process_group`，子进程是 session leader，pgid==pid），
  2 秒后 `SIGKILL`。**pid 取不到时不要回落成 `Pid::INIT`**（`kill(-1, …)` 会波及整个会话）。
- 子进程环境：`TERM` 按 terminfo 探测、`COLORTERM=truecolor` 固定；GDK_DEBUG 的恢复规则与
  `child_environment::restore_command` 一致，但 `pty-process` 的 Command 拿不到内部 `std::process::Command`，
  只能在 `pty.rs` 里按 `knowcraft_core::file_providers::ORIGINAL_GDK_DEBUG` 重写四行。
- TERM 探测（`xterm-24bits` 优先，回退 `xterm-256color`）：按序查 `$TERMINFO`、`$HOME/.terminfo`、
  `$TERMINFO_DIRS`（按 `:` 拆、跳过空项，空项按惯例等于内置目录）、`/etc/terminfo`、`/lib/terminfo`、
  `/usr/share/terminfo`；每个根下既看首字母子目录（`x/`）也看十六进制子目录（`78/`）。
  **只看 `/usr/share/terminfo` 会误判**：真彩条目常常只装在用户的 `~/.terminfo` 里（本机 `xterm-24bits`
  就是如此，系统里只有 `xterm-24`，两者不是同一条）。改完用 `infocmp <name>` 人工核实条目是否存在，
  但代码里不要调它（起子进程、失败信息在 stderr）。

## vt100 用法要点

- `Parser::new(rows, cols, scrollback_capacity)` / `set_size` 的 rows、cols 是 `NonZeroU16`；
  想要回滚传容量（本实现 4000），不想回滚传 0。
- 回滚偏移语义：`screen.scrollback()`＝从实时屏往历史回看的行数，**0 是实时屏**，上限 `scrollback_len()`；
  `screen.cell(row, col)` 已把偏移算进去，渲染不用自己平移。
- 单元格：`contents()` / `has_contents()` / `is_wide()` / `is_wide_continuation()`；宽字符的续格内容为空，
  按内容为空补一个空格即可保持列对齐（宽字符宽度与组合字符由库内 `unicode-width` 处理）。
- 屏状态：`application_cursor()`、`application_keypad()`、`bracketed_paste()`、`hide_cursor()`、
  `cursor_style()`（`Default`/`BlinkBlock`/`SteadyBlock`/`BlinkUnderline`/`SteadyUnderline`/
  `BlinkVerticalBar`/`SteadyVerticalBar`）、标题走 `Callbacks` trait。
- **它不回答终端查询**（DSR `\x1b[6n`、DA `\x1b[c`、OSC 10/11 取默认前景背景色）：自己在喂过的字节里
  扫这些子串，用 `cursor_position()` 拼 `\x1b[{row+1};{col+1}R`、用主题色拼 `rgb:rrrr/gggg/bbbb` 回写 pty。

## 渲染与配色

- 单元格宽度用 `area.create_pango_layout(Some("M")).pixel_size()` 量，字体即界面字体（CSS 里 `* { font-family: … }`），
  **界面字体被设成比例字体时网格会错位**——这是已知限制，改的话要在 `.terminal-pane` 里显式钉 `monospace`。
- 同一属性的连续单元格合并成一个 run，颜色用 cairo source 给，Pango 属性只用来表达粗体/斜体/下划线。
- 前景/背景取 `StyleContext::lookup_color("knowcraft_bg" / "knowcraft_surface" / "knowcraft_accent" / "knowcraft_dim_text")`
  与 `area.color()`；16 色 ANSI 按主题背景亮度选 Catppuccin Mocha/Latte 一份表；256 色索引按 xterm 规则算
  （0-15 走调色板，16-231 是 6×6×6 立方 `{0,95,135,175,215,255}`，232-255 是灰阶 `8+10*(i-232)`）。
- 会话活着时用 16ms 的 `glib::timeout_add_local` 把 pty 输出搬进屏模型；**只有屏内容/网格真变化时才 `queue_draw`**，
  否则空闲 shell 会 60fps 重绘。光标闪烁另用 500ms 定时器，面板关掉时让它 `ControlFlow::Break` 并复位标志位。
- 退出横幅占掉的一行要**从网格里扣掉**（`rows = (area.height() - banner_height) / cell_height`），
  这样最后一行输出进回滚而不是被横幅盖住。

## 输入

- Ctrl+Shift+C/V 复制粘贴，Ctrl+字母按控制字符编码（`Ctrl+@/Space`→0，`a-z`→1-26，`[`→27 …）；
  Alt 前缀 ESC；方向键与 Home/End 按 `application_cursor()` 在 `CSI` / `SS3` 两套编码间切换。
- 面板持有焦点时窗口快捷键全让位（除开合键），所以 Ctrl+L 等仍是 shell 的 readline 键。

## 与窗口层的接线

- 两条终端键：`TERMINAL`（F4）与 `TERMINAL_EXTERNAL`（SHIFT+F4），都在
  `ui/keys/bindings/window.rs` 与 `keyboard.rs::WINDOW_ACTIONS` 里，对应 window action
  `"open-terminal"` / `"open-terminal-external"`（`composition.rs` 注册），并要在
  `composition/tabs.rs::select` 的 `panes` 名单里跟上。两条都走 `keyboard/input_owner.rs::terminal_owner`
  的放行名单，否则面板有焦点时按不出来。
- 面板由窗口层拥有，通过注入让浏览器转发：`ViewState` 加
  `terminal_toggle: RefCell<Option<Rc<dyn Fn(Option<Location>)>>>`、`BrowserView::set_terminal_toggle(…)`，
  `WindowContent::new` 里
  `browser.set_terminal_toggle(Rc::new(move |location| pane.open_at(location.as_ref().and_then(Location::native_path))))`。
  参数是「在哪个目录开」：右键菜单传该条目目录，F4 传 `None`＝开合；`None` 时回退到该标签页的
  `active_location()`。`pane.rs::open_at` / `ensure_session(directory)` / `restart` 共用这一套。
- `BrowserView::open_terminal()` 有注入就走面板、没注入（chooser 等无面板的视图）仍起外部终端；
  `open_external_terminal()` 无条件走 `desktop.rs::launch_terminal`，`ui/terminal.rs` 的候选表原样保留。
  右键菜单里的二级菜单（`context_menu/item_options.rs::TerminalRow`，内嵌／外置两项）分别接
  `ViewState::open_terminal_panel(location)` 与 `ViewState::launch_external_terminal(location)`。
- 布局：`composition/layout.rs::browser_split` 把 `browser.widget()` 包进一个垂直 `gtk::Paned`（class `terminal-split`，
  `set_position(i32::MAX)` 停靠），再把这个 Paned 当作侧栏分栏的 end child——侧边栏与预览保持全高。
- 每标签页销毁时结束 shell：`WindowContent::dispose()` 里调面板的 `shutdown()`（SIGHUP→2s→SIGKILL）。
- state 与文案：`terminal_height`（默认 240 最小 120，写 `state.toml`），退出横幅两句新键在
  `data/locales/messages/{en,zh-CN}.json`。
