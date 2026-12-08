---
name: knowcraft-gui-work
description: Use when 在 knowcraft GTK4 壳层加改界面，先复用既有菜单与动作缝。
version: 1.0.0
author: yyc
license: MIT
metadata:
  hermes:
    tags: [gtk4, knowcraft, ui]
    related_skills: [rust-pitfalls, coding-standards]
---

# knowcraft GTK4 壳层改动

## When to Use

- 在 `crates/knowcraft` 里加改界面：预览面板区块、右键菜单、鼠标手势、面板显隐、i18n 文案。
- 用户报壳层行为问题：「菜单没图标」「单击就打开了」这类。
- 不适用：core 业务逻辑（`knowcraft-core`）、CLI 输出（`knowcraft-cli`）。

适用：`crates/knowcraft`（strata fork，GTK4 + gtk-rs）的界面改动。业务逻辑一律在 core，壳
只做展示与事件接线。

## 顺序

1. 定位落点：预览抽屉 `ui/preview/`、浏览器 `ui/browser/`、窗口组合 `ui/window/composition/`。
   用 `rg -n '<i18n 文案或动作名>' crates/knowcraft/src` 反查既有实现，别从类型名猜。
   自定义动作系统不在 core，在这三处：`model/action.rs`（`action.toml` 的 serde 结构
   `ActionConditions` / `ActionInput`）、`services/actions*.rs`（匹配与目录）、`adapters/local_actions.rs`
   （定义目录 `~/.config/knowcraft/actions/<id>/action.toml`）。库内外判定用 `knowledge::data_dir_path()`
   前缀比较，与预览区块显隐同一口径。
2. 对照下表的复用缝，有现成的就别手搭。手搭的部件样式与行为会跟全应用不一致，用户会退回来。
3. 接线：新状态字段进 `PreviewState`（`ui/preview.rs`），构造在 `ui/preview/drawer.rs` 的
   `DrawerParts` 里补，别只加一处。
4. i18n：新文案同时进 `data/locales/{en,zh-CN}.json` 与 `data/locales/messages/{en,zh-CN}.json`，
   四份键序一致；能复用既有键就复用（`Preview`、`Open`、`Open in New Tab`、`Open With…`）。顶层
   `*.json` 按 key 排序，新增键要插进排序位置，插完用 `python3 -c` 读两个文件比对「键集相同 +
   顺序相同」。`patch` 的模糊匹配会顺手把相邻键的译文当新值写进去（曾把 `No visual preview` 的中文改掉），
   改完逐行核对 diff。插键用 `scripts/insert_locale_keys.py <en.json> <zh-CN.json> <spec.json>`
   （spec 为 `{"键": "中文译文"}`，英文值＝键本身；脚本按 key 排序插入、去掉末行多余的逗号并断言两文件键序一致）。
   脚本曾把 spec 的中文写进英文文件，已改为英文值取 key 本身；跑完 grep 两个文件核对这两行，别只看脚本输出。
5. 验证：编译、测试、clippy 一律用 `terminal(background=true, notify_on_complete=true)` 起后台并显式传
   `workdir`（SOUL 现行要求：不论预计耗时多短都不许在前台等编译），起完立即结束本回合，等通知再分析；**不要在同一回合里
   用 `process_manage wait` 轮询等它**——回合内的等待用户也会当成前台编译来问。
   命令：`cargo build -p knowcraft`。
   收尾用 build，**不先跑 `cargo check`**：用户要求一律直接 `cargo build -p knowcraft`，错误从 build 输出里看
   （2026-12-04 决定，取代此前「先 check 收敛错误、最后 build 定稿」；理由是同一 crate 的分析要跑两遍。
   新增依赖首次构建时需联网拉取，之后依赖已编过，单次 build 的时间主要花在本 crate 上）。
   构建常卡在 `Blocking waiting for file lock on build directory`：抢锁的是 Emacs 里 rust-analyzer 的
   `cargo check --workspace --all-targets --keep-going`，它会自己结束，**不要 kill 它**。它的 `--all-targets`
   正好覆盖 `#[cfg(test)]` 代码（本 crate 的 build 不编译测试目标），所以手改过测试夹具时留意编辑器报的
   diagnostics，那是免费的验证通道。
   **后台命令把 stderr 落盘，不要 `| tail -N`**：`cargo build -p knowcraft 2>/tmp/kc.log; grep -c '^error' /tmp/kc.log`。
   用 `tail` 截输出会把前面的错误吃掉，只剩最后一条，等于白等一轮完整编译才拿到全表。**不跑也不构建本 crate 的测试目标**：`cargo test -p knowcraft …`、
   `cargo build -p knowcraft --tests`、`cargo clippy --all-targets` 都算 GUI 测试范围，用户反复纠正过
   「不用跑 GUI 的测试」——「只编译不运行」不是豁免理由。`cfg(test)` 目录下的改动（例如 `src/qa/tests/*`）
   普通 build 覆盖不到，就把它写进报告的未验证项，不要为了编译它去构建测试目标。
   GUI 观感只能实机看，报告里单列「要你点验」的项。
   `cargo build -p knowcraft` 单次 7~30 分钟（实测 15m54s；与其它 cargo 争 target 锁时到过 31m35s）：**把本轮编辑全做完、diff 定稿后再起一次构建**，改一行编
   一次会白等十几分钟；只有新失败或新 warning 出现才值得重编（回来先 `process_manage` 取上一次的输出）。
   不在仓库里跑 `rustfmt` / `cargo fmt`（用户叫停过；仓库本身不是 rustfmt 干净的，整仓格式化会搅动无关代码）。

## 复用缝（不要重写）

| 需求 | 复用 |
| --- | --- |
| 列表项右键菜单 | `ui/browser/context_menu/` 的 `context_menu_option(icon, label, ContextHint)` + `context_menu_popover(&content)` + `show_context_popover(&popover, &scroll, anchor, x, y)`；容器 class `folder-context-menu`，popover class `folder-context-popover` |
| 菜单图标 | 与既有菜单同类动作一致：预览 `EYE`、新标签页 `PLUS`、打开 `EXTERNAL_LINK`、打开方式 `APP_WINDOW` |
| 右键菜单里的二级菜单 | `context_menu/options.rs::submenu_row(&header, [&child, …])`，返回带 `SUBMENU_ROW_CLASS` 的包裹 Box，子项在 `SUBMENU_ENTRIES_CLASS` 的盒里（`Open in…`／新的 `Open in Terminal` 都是这个形状）。**看得见的菜单是模型渲染出来的**：`context_menu/commands.rs::sections` 按这些 class 把手搭的行解析成 `Row::{Leaf,Submenu}`，再建 `gio::Menu` + `PopoverMenu`（子菜单用 NESTED）。所以子项当普通菜单项接 `on_click`/`on_entry` 即可，图标与 `ContextHint` 快捷键描述都会带过去，**不要自己搭 popover 或嵌套 Revealer**（这两个 class 在 `style.css` 里根本没有样式） |
| 把所选文件复制/移动到指定目录 | `ViewState::show_transfer_dialog(entries, move_sources)`（`ui/browser/transfer/destination_dialog.rs`，走内建选择窗口 + `TransferRequest`）；单项右键菜单的 Copy to… / Move to… 已接（`context_menu/item_menu.rs`），目标在库外时只拷贝、不登记（`app/browser/knowledge_sync.rs`）。**「导出/另存到某个目录」已经就是它**——想加这类菜单项前先查这条 |
| 知识库动作（导入/导出/归档/重新索引） | 条目集判定与内置项在 `ui/browser/context_menu/actions.rs::kc_selection_items`（含 KC Actions 子菜单），文件夹背景在 `kc_folder_items`；动作本体不在这两个函数里，经 `browser.set_knowledge_handlers(…)` 注入的 handler 缝（`ViewState` 里的 `*_handler` RefCell）转到 `ui/window/knowledge_dispatch.rs` 的 `run_import` / `reindex_file` / `run_archive` 等。加一个动作＝菜单判定 + handler 字段 + assignment 三处齐改 |
| 库内/库外有别的菜单项与动作条件 | `ui/actions.rs::scope_of(path)`（按 `knowledge::data_dir_path()` 前缀，与预览区块显隐同一口径）算输入在哪一侧；`ActionConditions.scope`（`library`/`outside`，缺省不限）在动作清单里声明，`ActionInput.scope` 由输入构造点填 |
| 后台查询回主线程 | `ui/preview/ai.rs` 范式：`thread::spawn` + `mpsc` + `glib::timeout_add_local(50ms)` + `Rc::downgrade` + generation 序号丢过期结果 |
| 切换选中时的防抖 | `glib::timeout_add_local_once` + `SourceId` 存字段，闭包内先 `take()` 自己的 ID（见 rust-pitfalls 规则 12，否则移除死 ID 会 abort） |
| 在浏览器中定位文件 | `BrowserView::reveal_location(Location::local(path))`，浏览器选中后预览跟随 |
| 用默认程序打开 | `ui/browser/desktop.rs::open_location(&Location, parent_widget, &Rc<Browser>)` |
| 选择打开方式对话框 | `ui/browser/desktop.rs::show_open_with_fallback(…)`，async，用 `MainContext::spawn_local` 调 |
| 新标签页/新窗口打开 | window action `win.open-tab-at` / `win.open-window-at`，参数为 `gio::File::uri().to_variant()` |
| 让浏览器打开某条目的预览 | `Rc<Browser>::request_preview(entry)` |
| 取当前浏览器视图 | `PreviewState::keyboard_view` 的 `WeakBrowserView::upgrade()` |
| 打开 URL 或 `mailto:` | `ui/virtual_preview/pointer.rs::open_web_link`（`gio::AppInfo::launch_default_for_uri`，失败弹「Unable to open link」）；`ui/browser/desktop.rs` 另有 async 版本 |
| 抓取 URL 进 captures | `Knowledge::capture_url`（`knowledge.rs`）；后台执行 + 状态反馈范式 `ui/window/knowledge_dispatch.rs::run_capture(url, refresh, feedback)`，`refresh` 传浏览器刷新、`feedback` 传状态栏 |
| 选区浮出工具条 | `annotation::AnnotationToolbar`，文档／源码／PDF 三面共用（PDF 经 `preview/pdf/toolbar.rs::PdfToolbar` 包一层）；构造点三处：`virtual_preview.rs`、`preview/source_view.rs`、`preview/pdf/toolbar.rs` |
| 工具条显隐门控 | 文档与源码面看 `document_id`；PDF 面看 `annotations_allowed`（由 `preview/pdf.rs::annotation_access` 算出，未登记、只读、加密、签名一并为假）。两者不是同一个判断，改门控三面都要单独看 |
| 单元格悬停提示（次要信息进 tooltip） | `ui/hover_tooltip.rs::install(widget, Rc<RestGate>, text)`，`text` 是 `Fn(&gtk::Widget, f64, f64, Instant) -> Option<String>`；目前只有列表行的文件名提示用它（`browser_modes/list_factory.rs::install_name_tooltip`，装在整行上）。要往别的单元格再装一个（GTK 命中的是指针下最内层 `has_tooltip` 控件，嵌套不打架）属于新增改动，**先问用户**：把列里放不下的信息挪进 tooltip 这种顺手补法被退回过一次 |
| 列表列宽 / 最小宽 | `ui/browser_modes/list_columns.rs` 顶部 `LIST_COLUMN_WIDTHS` / `LIST_COLUMN_MIN_WIDTHS`，下标＝`ListColumnId::index()`（Name/Mode/Size/Type/Modified）；用户拖拉过的宽度写在 `~/.local/state/knowcraft/state.toml` 的 `[browser_list_columns]`，**存档优先于默认值**，只改常量对已有用户无效 |
| 内嵌终端面板（F4） | `ui/terminal/{pty,emulator,render,input,selection,pane}.rs`；`ui/terminal.rs` 只留外部终端模拟器候选表。面板挂在 `composition/layout.rs::browser_split` 的垂直 `Paned`（class `terminal-split`）里，`WindowContent` 每标签页一份并 `shutdown()`；`BrowserView` 只持有注入的 `terminal_toggle`（`set_terminal_toggle`，参数 `Option<Location>`：菜单按点击目录启动 shell，F4 传 None 跟标签页目录），F4 两条路径（`keyboard/commands.rs` 与 `win.open-terminal`）都汇到它，Shift+F4 走 `open_external_terminal` / `win.open-terminal-external`（`WINDOW_ACTIONS` 表里两条，面板持焦点时这两条仍归窗口）。焦点归属靠 CSS 类 `terminal::PANE_CLASS`（`keyboard/input_owner.rs::terminal_has_focus`）。`pty.rs` 的 `TERM` 按 terminfo 探测：`xterm-24bits` 存在就用它，否则 `xterm-256color`（搜 `TERMINFO`、`~/.terminfo`、`TERMINFO_DIRS`、`/etc|/lib|/usr/share/terminfo`，目录名取首字母或首字节十六进制） |
| 右键菜单二级菜单（如「在终端中打开」拆内嵌/外置） | `context_menu/options.rs::submenu_row(header, [entry; 2])` 造行（class `item-context-submenu` / `item-context-submenu-entries`），参照 `item_options.rs::OpenInRow`；菜单真正显示的是 `actions.rs` 从这些手工行镜像出来的 `PopoverMenu`，`commands.rs::Row::Submenu` 会自动把 header 变子菜单、把每条的 `sensitive` 与 `clicked` 接回去，无需为新行写动作。行的 `ContextHint` 决定右侧键位提示（`shortcut_reference::ContextHint` + `default_hint`） |
| 新面板停靠在某个分栏下（终极端、侧栏区块） | `ui/preview/layout.rs::attach_split` 的范式：窗口层建 `gtk::Paned`、把子控件塞进去、面板只负责往里 `set_end_child` 并挂 `connect_position_notify`。停靠＝`split.set_position(i32::MAX)` + 子控件 `set_visible(false)`，恢复＝`height - 面板高度` 夹到最小高度。**必须记一个 `restoring: Cell<Option<i32>>`**：自己 `set_position` 后 GTK 会回一次 `position_notify`，不比对这个值就会把夹紧后的位置当成用户拖出来的高度存进 state.toml |
| 面板高度/宽度持久化 | 字段加在 `ui/preferences/ui_state.rs` 的 `StoredState`（`Option<T>` + `skip_serializing_if`），同文件写 `pub(in crate::ui) fn xxx()` / `set_xxx()`，再到 `ui/preferences.rs` 的 `pub(in crate::ui) use ui_state::{…}` 列表里加名字。存档值要在读取时 `.max(最小值)`，比最小值还小的存量按最小值算 |
| 新增一条 settings.toml 偏好项 | 五处一起改：`ui/preferences.rs` 的 `Preferences` 字段（带 `#[serde(default, skip_serializing_if = …)]`，不加 default 旧文件加载就断）；`ui/preferences/defaults.rs` 的 `Default` 字面量与 `ui/preferences/fixtures.rs` 的测试夹具字面量（**加字段的编译错误只出在这两处**，`rg -n 'Preferences \{'` 先列全）；`ui/preferences/stored.rs::normalize_loaded` 的归一化；某个 `*_settings.rs` 里的 `fn xxx()` / `set_xxx()` 对（读不副作用，写比较后再改内存并 `save_preferences()`）。设置页行用 `ui/settings.rs::control_row(title, description, &control)`，文案键同步四份 locale |
| 把焦点交回文件列表 | `BrowserView::focus_file_view()`（`ui/browser/view_modes.rs`）。标签页切换要记住的焦点面在 `composition/tabs.rs::select` 的 `panes` 数组里，新增的面板得加进去，否则切回该标签页时焦点落到列表 |

跨模块用私有 helper 时不要复制实现：把它提到 `pub(in crate::ui)`，并在 `ui/browser.rs` 顶部的
`pub(super) use crate::ui::browser::…::{…}` 列表里加名字；`ui` 下其他模块再用
`super::super::browser::<fn>` 调用。

## 键盘归属（新面板接管按键时必看）

窗口层控件要吃掉按键时，分三步接：

1. **注册归属**：在 `ui/window/keyboard/input_owner.rs::input_owner` 的链条最前面加一个 `fn xxx_owner`，
   命中就返回 `Some(Proceed)`（把事件放给聚焦的控件），未命中返回 `None` 让后面的阶段继续。判定「焦点在
   我的面板里」走 CSS class，不持有面板句柄：`std::iter::successors(RootExt::focus(&self.window),
   Widget::parent).any(|w| w.has_css_class(PANE_CLASS))`（`operation_card_focused` 就是这个写法，
   自制一个 class 常量放在面板模块里 `pub(in crate::ui)` 出去）。
2. **保留自己的开关**：面板里的按键要原样送给内部程序，所以窗口动作**只在 `keyboard.rs::window_action`
   里才拦得住**。`handle_key` 返回 `Proceed` 时 `connect_key_presses` 会紧接着调 `after_yield` →
   `window_action`，只在 `input_owner` 里返回 `Proceed` 并不能阻止加速键抢键。做法是在 `window_action` 里加
   「面板持有焦点且该 command 不是本面板的开关 → `Proceed`」。
3. **决定哪些键仍归窗口**：只留用户点名的那个（如 F4 开合面板）。其余（Ctrl+L、Ctrl+F 这类）留给内部程序，
   否则 shell 的 readline 键会被窗口拿走，与「面板吃掉除开关外的所有键」的约定相反。
   实现是 `keyboard.rs::window_action` 里那行 `*command != TERMINAL && *command != TERMINAL_EXTERNAL &&
   self.terminal_has_focus()`：新加的窗口命令默认不在白名单里，面板持有焦点时就送给 shell，不必额外改动；
   想让某个新键在面板里也生效，才把它加进那个判断。

对应地，`ui/window/tests/keyboard_dispatch/overlay_focus.rs` 里 `window_accelerator_actions_yield_to_modals_and_inline_edits`
逐个断言窗口加速键「跑过」。新面板一旦抢焦点，排在它后面的加速键就不会运行——**改产品行为时顺手把这个测试的
判据改成「面板是否打开」**（`AcceleratorEffects` 换字段、`ran()` 改判据、`toggles()` 加上该动作），并在
`WindowContent` 上加 `#[cfg(test)] pub(super) fn …` 访问器（`pub(super)` 在 `ui::window` 内可见，测试模块在
同一子树里）。这类测试跑不了，写进报告的未验证项。

同类还有第二处，别只改一个：任何「按顺序逐个派发加速键并断言都跑过」的表都会因为面板抢走焦点而挂。
摸排用 `rg -n 'Key::F4|Key::F5' crates/knowcraft/src/ui/window/tests`，命中的表（如
`keyboard_policy.rs::WINDOW_SHORTCUTS`）把开面板的那项**移到表尾**，否则它后面的项（F5、Ctrl+\）会被
送给 shell 而不再触发窗口动作；新增的开面板快捷键也一并追加到表尾。

## 新增命令/键位要同步的面（漏一处用户就能看见）

在 `ui/keys/bindings/*.rs` 里加一个 `Command` 只是第一步。先 `rg -n '<同类既有命令名>' crates/knowcraft/src`
反查引用面，再逐个补齐：

1. 动作注册：`ui/window/composition.rs::install_browser_actions` 的 `add_guarded_window_action`（动作名）
   与 `ui/window/keyboard.rs::WINDOW_ACTIONS` 里「命令 → 动作名」的条目。另有两处按字符串名维护的清单，
   用 `rg -n '"<动作名>"' crates/knowcraft/src` 核实：`composition/tabs.rs` 里 `window.connect_unrealize`
   的 `window.remove_action` 名单（漏加则窗口析构后动作残留），以及 `keyboard.rs::window_action` 的面板
   白名单（见「键盘归属」）。面板持有焦点时该命令要不要仍归窗口，见「键盘归属」一节。
2. 设置页的行名：`ui/settings/keyboard.rs::NAMES` 加 `(命令, "文案键")`。**漏了设置页直接显示命令 id**
   （`name()` 回落到 `command.id()`），Rust 编译不报错；`settings/keyboard/tests.rs::every_command_row_has_a_name_in_every_catalog`
   会断，它同时要求该文案键在每个 locale 都能翻译——所以 2 与 3 必须一起做。
3. 文案键：进 `data/locales/messages/{en,zh-CN}.json`，英文值＝键本身（见「顺序」第 4 步的插键脚本）。
4. 快捷键参考面板：`ui/shortcut_reference.rs` 的 `default_sections` / `command_sections` 加行（含
   `ContextHint`），描述文案与第 2 步共用一个键。
5. 键位冲突名单：`ui/keys/conflicts.rs` 的 `IN_DEFAULT_TEXT_FIELDS` 一类名单按同类命令决定（窗口级开合键
   如 F4/Shift+F4 是成对出现）。
6. 要菜单入口时照「复用缝」表的 `submenu_row` / `context_menu_option` 走，不要手搭 popover。
7. 测试面：`rg -n 'Key::<键>' crates/knowcraft/src/ui/window/tests`（按顺序派发加速键的表要改，见「键盘归属」一节）。

最小可用面是 1+2+3+4；只做 1+3 时编译照样通过，但参考页缺条目、设置页显示命令 id。收尾
`cargo build -p knowcraft`；GUI 测试不跑，没跑到的那几条写进报告的未验证项。

## 清理/去冗余改动（判据是净行数，只降或持平）

用户要「清理不必要的代码」时，唯一起作用的判据是 `git diff --numstat` 的净行数（他逐行核对）。按此顺序做：

1. **先分类再动手**。项只有两类：
   - 能整块删（死代码、没人调的查询应答表、多余的键位分支、只供炫技的动效）→ 真减行，但都是功能取舍，
     **先问范围**，没点头不砍功能。
   - 只是写法可省（提前算改惰性参数、加早退守卫、抽重复兜底、加形参少测一次）→ 运行时更省，**必然加行**
     （多行签名、`impl Fn()`、守卫、注释）。它不是清理项，是另一个提案。
2. **别先做第二类**。它不改行为、不需要用户拍板，做起来最顺手，但做完净行数上升，用户会问「清理完怎么更多了」。
   先做第一类；第二类要动就单独报，标明预期行数变化，等他选。
3. 动手前**逐项报预期行数变化**（`+N/-M`），做完报实际值；估大了（如估 15~25 行、实际 10 行）也要直说。
4. 判断「这段能删」前先读它在调用链里的**分支优先级**：`input.rs::encode` 的 `special()` 排在 `control`
   之前，删掉 `Key::Tab => b"\t"` 那一臂看起来等价，实际让 Ctrl+Tab 什么都不发。等价性要按「上游分支顺序 +
   下游收到的字节」验证，不能只看局部。
5. 放心用的净减手法：删只转发一次的包装（`ViewState::launch_external_terminal` 这类）、把两处重复的前缀
   处理收进一个 `fn f(x: &[u8])`（`input.rs::prefixed`）、把可见性从 `pub(in crate::ui)` 收到 `pub(super)`、
   删掉没人引用的 `#[cfg(test)]` 之外的访问器。抽 helper 若与现状等行（`open`/`restart` 抽
   `sync_grid + ensure_session` 就是等行），**不做**并说明原因。

## 尺寸类改动（列宽、面板宽、截断）

用户抱怨「这一列/这块太宽（太窄、被截断）」时按此顺序走，别先改数值：

1. 定位宽度来源，三种可能：列表列宽＝`ui/browser_modes/list_columns.rs` 的两个常量数组；面板/抽屉宽度＝
   `ui/preferences/ui_state.rs` 的 state.toml 字段；纯样式＝`style.css` 的 `min-width` / `padding`。
2. 量出内容真实宽度再定数值：`scripts/measure_text_width.py <字号px> '<文本>'`（Pango 按指定字号测）。
   列表行基准字号是 `style.css` 的 `window { font-size: 13px }`；`.list-metadata-cell` 自带 12px
   左内边距，**列宽 = 文本宽 + 12**；表头自身宽度也是下限（`.list-heading-button` 有 0 12px 内边距）。
3. 给用户一张表：每个候选写法的「文本宽 / 需要的列宽 / 相比现状省多少 / 受什么下限约束」，**让他选**。
   改内容（例如权限列只显示符号还是只显示八进制）是产品取舍，不要替他定；两个都报数据+取舍即可。
4. 改完报告里写明两件事：state.toml 里的存档宽度会覆盖新默认值；运行中的实例持有内存旧值，要重启。

## 交互约定（用户明确要求过）

- 面板/列表行：单击只选中，双击才执行打开类动作；不要把打开挂在单击上。
- 右键菜单每一项都要有图标，整份菜单走上面那套 helper，不要自定义 popover 与按钮样式。
- 预览面板里新增的区块只在文件位于知识库数据根目录内时显示（`knowledge::data_dir_path()` 前缀
  判断），库外文件整体隐藏并且不发起查询。
- 面板行保持单行：次要信息（完整路径、位置）进 tooltip，不要在一行里堆两个标签；用户把双行面板行
  退回过单行。
- 文案一律 `crate::i18n::tr(...)`，不写字面量。
- 列宽、列内容、tooltip 这类改动只做用户点名的那部分。最小宽度、tooltip 的文本形式与落点（挂在哪
  个单元格上）、清改 `~/.local/state/knowcraft/state.toml` 里的已存值，都是额外决定，先问再动。
  用户要的是逐步收紧范围，不是顺手补齐。

## 列表列（List 视图）的事实

- 默认宽度与最小宽度在 `ui/browser_modes/list_columns.rs` 的 `LIST_COLUMN_WIDTHS` /
  `LIST_COLUMN_MIN_WIDTHS`，下标序为 Name/Mode/Size/Type/Modified。宽度按界面缩放存进
  `~/.local/state/knowcraft/state.toml` 的 `[browser_list_columns]`；**有存值时改默认值不生效**，
  且运行中的 GUI 会回写该文件（实测改完 10 分钟内被覆盖一次）。
- 加载骨架的占位宽度另在 `ui/browser_modes/list_pane.rs` 的 `skeleton_heading_width` /
  `skeleton_row_width`。
- 单元格文本：Mode 走 `ui/browser/properties.rs::format_permissions`，它只返回符号串
  `"drwxr-xr-x"`；带八进制的完整形式 `"drwxr-xr-x  755"` 由属性对话框那行自己拼
  （`properties.rs::update_permission_editor`）。Size/Type/Modified 见 `ui/browser_modes/metadata.rs`。
  字号 13px（`window { font-size: 13px }`）、字体由 fontconfig 解析 `Sans`（本机为微软雅黑），
  元数据单元格还有 12px 左内边距。
  量宽度用 Pango 直接测，比看界面估准：`drwxr-xr-x  755` = 97px，`drwxr-xr-x` = 65px，`755` = 24px。
- 双击列分隔条会按内容自动适配宽度（`ColumnResize::begin` 里 400ms 内两次按下），改列宽前先想这一点。

## 索引与文档预览

- 写路径只登记不建索引，壳层负责空闲补索引：登记动作（导入、新建、移动）后调
  `knowledge::request_idle_index()`（经 `MainContext::invoke` 回主线程做 30 秒防抖），
  `main.rs::ensure_knowledge` 另起 5 分钟周期兜底（`start_index_scheduler`）；两者都汇到
  `spawn_index_pass()` → `warm_index()`。手动索引是另一条：KC Actions 子菜单的「重新索引」→
  `knowledge_dispatch::reindex_file` → `Knowledge::reindex_path`；目录同样走它。
- 「重新索引」菜单项只此一处：`ui/browser/context_menu/actions.rs::kc_selection_items` 里的
  `kc-reindex`，判定 `entries.len() == 1 && all_in_knowledge && !in_trash`。同一函数里的 `paths`
  **已滤掉目录**，目录场景要另取 `entry.location.native_path()`，否则目录分支永远进不去；
  文件夹背景菜单 `kc_folder_items` 没有该入口（库内只给导出）。
- 登记新文件是壳层职责：core 的增量索引只处理 store 里已有记录，目录 scope 也只是按前缀匹配 +
  递归统计未登记（`index_maintenance.rs::within_scope` / `count_unregistered`）。所以对目录重新索引
  得先 `collect_pending` 登记子树（`register_kind` 按 inbox / archived / 其余分区 选登记方式），
  再跑增量索引，否则目录下未登记的新文件什么都不会发生。
- 提示通道两套，别混：进度与结果（导入、索引逐篇、结束摘要、失败原因）走
  `ui::notice::show_status` / `show_notice`，落在窗口浮动的进度坞（`ui/progress_dock.rs`）；
  `ShortcutFooter::show_feedback` 是底部快捷键栏那行 2 秒临时文字，只留给快捷键类提示。
  改某个动作的提示落点属用户可见行为，先问再动。
- 索引进度的 UI 反馈靠轮询，不是回调：进度快照在 `knowledge::IndexProgress`（Running/Finished），
  UI 侧在 `ui/window/composition/layout.rs::bind_knowledge_handlers` 末尾起 500ms
  `glib::timeout_add_local` 调 `poll_index_progress()`，用 `ui::notice::show_status` 显示。
  文案键 `Indexing %{done}/%{total}: %{name}`、`Indexed %{count} files`、
  `Indexed %{ok} files, %{failed} failed` 在 locale 里早已存在，别另造键。
- `ACTIVE_INDEX`（行徽标的 `indexing` 状态）只有 `reindex_path` 会写；空闲批次不写它，所以行上不会出现
  「正在索引」标记。要加就把 `warm_index` 的进度回调同时写进 `ACTIVE_INDEX` 并触发列表刷新。
- 文档预览解析器（`services/document/html.rs`）是 tokenizer 级，不做浏览器的畸形 HTML 修正：`<head>`
  这类省略元素按「跳过深度」计数，文件里出现 `<head><head>…</head>`（保存的网页很常见）时，唯一那个
  闭合标签解不掉跳过状态，`<body>` 之后内容被整段丢弃，预览报
  "Rendered preview found no supported document content"（落点：`document.rs` 的 blocks 为空判定）。
  修法是 `skip()` 里忽略「栈中已存在的同名省略标签」、不再叠加深度。

## 已知坑

- 给子进程设环境时，`pty-process` 一类自带 `Command` 的库拿不到内部的 `std::process::Command`，`child_environment::restore_command` / core 的
  `file_providers::restore_command_env` 都套不上：照抄那 4 行 GDK_DEBUG 规则（`ORIGINAL_GDK_DEBUG` → 移除它、按值设或删 `GDK_DEBUG`）并在注释里指回
  `child_environment`，别只写「环境同口径」。
- 本 crate 的 lints 是 `unused_must_use = deny`、`allow_attributes = deny`；cairo 的 `Result` 与 deprecated 的 GTK API 两处具体做法见本节后面的条目，不要用 `#[allow]`。
- `gdk::KeyEvent` 上取修饰键是 `modifier_state()`，没有 `state()`；取键值 `keyval()` 返回的是 `gdk::Key`（不是 u32），比较直接用 `gdk::Key::F4` 这类常量。
  带 `self: &Rc<Self>` 接收者的方法只能从 `Rc<Self>` 调用，回调里升级出的 `Rc` 可以，`&self` 方法内部调用会报「no method found」。
- 自绘控件若在 `cfg(test)` 之外只被测试用，加 `#[cfg(test)]`，否则 `dead_code` 警告会进普通 build。
- core 的 pub 枚举加变体（如 `MessageCode` 加 `NoctaliaInstalled`）时，本 crate 的穷尽 `match` 会报 E0004：
  文案出口在 `ui/settings/integrations.rs::desktop_message_text`，每个变体配一个 `crate::i18n::tr` 键，
  能复用既有键就复用（同类语义的 `…FilesPreserved` 共用同一句）；新键要在两个顶层 locale 文件里同步插入。
  只构建 core/cli 发现不了，收尾必须 `cargo build -p knowcraft`。
- GTK 容器断言：`ScrolledWindow` 会把子控件包进 `GtkViewport`，`child()` 不等于 `set_child()` 的
  入参；按真实层级用 `ancestor(...)` 判断（详见 rust-pitfalls 规则 15）。
- 回调里用 `RefCell` 字段前先 `take()`，别在同一函数里先后借用同一字段。
- 给结构体加字段前先 `rg -n '<Struct> \{' crates/knowcraft/src` 把所有字面量构造点列齐、写进改动
  清单：`ActionConditions`、`ActionInput` 这类在 `ui/settings/actions/editor.rs` 与 `model/action/tests.rs`
  里都有字面量，漏一处编译就断。批量改这种字段时不要先改一半再去报名单——用户中途叫停会留下一个
  编译不过的工作区。
- 文本选区浮层：`DocumentTextView` 的父类是 `gtk::TextView`，自带文本菜单（Cut/Copy/Paste）。新增
  `BUTTON_SECONDARY` 控制器要放 `PropagationPhase::Capture` 并在 pressed 里 `Stop` 传播把它屏蔽掉，
  否则自带菜单与自定义菜单同时弹出。右键在 Capture 相位还会先清选区，取选中文本与矩形都要在
  pressed 里做。
- 同一面上已有的手势会撞车：`preview/source_view.rs` 有一个 Capture 相位、不带 `set_button` 的
  `GestureClick`，右键释放时会触发它自己的选中处理，与新增右键菜单叠加。加右键菜单前先把既有
  同类手势限定成 `BUTTON_PRIMARY`。
- `action.toml` 的版本校验是严格相等（`ActionDefinition::validate` 里 `schema_version != ACTION_SCHEMA_VERSION`
  即 `UnsupportedSchema`），直接把常量 +1 会让所有既有清单与几十处测试夹具一起失效。加字段时改成区间校验
  （新增 `MIN_ACTION_SCHEMA_VERSION`，判 `(MIN..=CURRENT).contains(...)`）：旧清单继续可读，新写的才用新版本。
- 设置页动作编辑器的状态字段是两处：`EditorForm` 不持有子结构，`Conditions` / `RunChoices` 的控件与
  `Rc<Cell<_>>` 在 `EditorForm::new` 的 `Self { … }` 里被逐个复制出来。加一条条件或选项要同时改子结构、
  该子结构的构造块、`EditorForm` 字段与它的字面量四处，漏了只报 `no field … on type &EditorForm`。
- 扩这种长字段列表时，`patch` 若回 `Non-exact match (strategy: context_aware)`，逐行核对 diff 边界：
  它会顺手吃掉相邻行的 `pub(super)` 或把 `}` 错位，不检查就继续会带着格式损坏往下写。
- i18n 解析机制：`build.rs` 用 `rust_i18n_support::load_locales("data/locales")` 把顶层
  `<lang>.json` 与 `messages/<lang>.json` 合进同一 locale，键只写在其中一份也能解析。
  「四份同步、键序一致」是约定，不是解析前提——别把「`messages/` 里没有这个键」当成 bug 去排查。
- 把偏好从 settings.toml 挪到 state.toml（`ui/preferences/ui_state.rs`）时会踩：这些值仍有 GTK 绑定在读
  （`bindings.rs::bind_preference`），而绑定只在 `Preferences` 变化时重新求值。写入后必须调
  `PreferenceManager::publish_state_change()`（内部 `changes.notify_unrecorded(self)`，即 folder settings
  那套），否则界面不刷新。用例 `ui::preferences::tests::preferences::list_column_visibility_preserves_default_sort_and_publishes_once`
  断言的正是「改可见性要广播一次」。state 写入函数返回「是否变化」，只在真变化时发布。
- 只想改列表单元格的文案时，改共享函数的返回值语义，不要另拆 helper。
  `ui/browser/properties.rs::format_permissions` 有两个调用点：列表单元格
  （`ui/browser_modes/metadata.rs::entry_mode`，经 `ui/browser.rs` 的 `pub use` 转出）与属性对话框
  （`properties.rs::update_permission_editor`）。让本体只返回符号串 `drwxr-xr-x`，八进制由属性对话框
  那一行自己接：改 2 个文件 `+5 -3`。另拆一个 `format_permission_symbolic` 再改 re-export、再改两处
  调用，是 4 个文件 `+13 -6`——用户按 `git diff --numstat` 逐行核对，会退回来重做。
- 权限区的显示链路：`update_permission_editor`（`properties.rs`）三处调用——对话框打开读到
  `unix::mode` 后首次填充、用户点 r/w/x 位或可执行开关时的乐观更新（`request_permission_change`）、
  chmod 失败时的回滚。入口是文件/文件夹右键菜单的 Properties（`context_menu/item_menu.rs`、
  `context_menu/folder_menu.rs`）与选择器动作 `Actions::Properties`（`chooser_context.rs`）。改文案只动
  文本拼法，别碰这三条路径的时机。
- `~/.local/state/knowcraft/state.toml` 由运行中的应用回写（列表列宽等）：手改它之前先让用户退出应用，
  否则实例退出或交互时按内存里的旧值覆盖回去；改完必须重启才生效（`ui_state.rs::load_once` 只在启动读
  一次）。想改用户看到的宽度，改常量不够，存档值要一起处理，并在报告里说清这点。
- 删控件/删功能后要扫的引用有两类，只扫一类会漏：`crates/knowcraft/src` 里的单测，以及
  `crates/knowcraft/tests/qa/scenarios/**/*.jsonl` 的 QA 场景——场景按角色与可访问名匹配控件
  （如 `{"role":"toggle button","name":"Owner read"}`）。场景没有注册清单，harness 的 `planned_tests()`
  按目录枚举文件，删掉 jsonl 即自洽；场景头部的 `cost`/`quality` 只由同一文件的 `check_cost` /
  `check_quality` 校验，不需要改别处。只在 `src` 里 grep 就宣称「没有测试引用」会被退回来。
- 抽出去的 QA 协议字段顺链一起删：只为被删控件存在的检查种类（如按 mode 位的 `mode_bits`）连它的解析
  单测一并删，别留成「协议支持但无人使用」的字段。
- gtk-rs 0.11 的取值方法名与直觉不同：按键修饰键是 `gdk::KeyEvent::modifier_state()`（没有 `state()`，
  写错报的是一句「trait bounds were not satisfied」）；`keyval()` 返回的是 `gdk::Key` 而不是 u32，
  字符用 `key.to_unicode()`，和 `gdk::Key::C` / `Key::c`（大小写各一个常量，Shift 会换成大写那个）比较。
- 需要把 GTK 事件原样交给输入法时必须用 `gtk::EventControllerLegacy::connect_event`（它给 `&gdk::Event`），
  再 `IMMulticontext::filter_keypress(event)`；`EventControllerKey` 的回调只有 keyval，拿不到事件对象，
  `filter_keypress` 调不了。IM 还要 `set_client_widget(Some(&widget))`、聚焦时 `focus_in()`、
  draw func 里 `set_cursor_location()`。
- 从 `StyleContext` 取命名主题色（`area.style_context().lookup_color("knowcraft_bg")`，
  自绘控件取色就这么做）在两个 API 上都是 deprecated：函数上方加
  `#[expect(deprecated, reason = "GTK exposes named theme colors through StyleContext")]`，
  别用 `#[allow]`（仓库 `allow_attributes = "deny"`）。
- 本 crate 开了 `unused_must_use = "deny"`，cairo 的 `context.fill()` / `set_source_*` 都返回 `Result`：
  自绘代码里包一个 `fn fill(context: &cairo::Context) { let _ = context.fill(); }`，不要每处写 `let _`。
- 会在回调里再进自己的方法（`close()`、`restart()` 这类会被定时器与按键回调调用的）要写成
  `fn close(self: &Rc<Self>)`；写成 `&self` 后从 `&self` 的方法里调用会报 `no method named … found`。
- 新开 `#[cfg(test)]` 才能用到的访问器要在方法上加 `#[cfg(test)]`，否则普通 build 会报 dead_code 警告，
  而这类访问器往往只给 GUI 测试用（构建测试目标本身在禁止范围内）。
- 文本型偏好项的 Entry 不要在 setter 里 trim：`bindings.rs::bind` 用 `previous` 记上一次的值，只在值变化时
  回填控件，setter 一 trim，输入过程中的尾随空格就被抹掉、光标跳到行尾。归一化放到加载时
  （`normalize_loaded`）与读取（执行）时做。也不必为此新加 `bind_entry`：`bind_preference` 加
  `connect_changed` 就够，`bind_number` 的 `connect_value_changed` 是同一范式。
- 报告里写明哪些项没验证：图标渲染、双击/右键手感、区块显隐这类只能实机确认。
