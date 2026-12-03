---
name: knowcraft-core-cli-work
description: Use when 改 knowcraft-core 或 knowcraft-cli 的业务与检索。
version: 1.0.0
author: yyc
license: MIT
metadata:
  hermes:
    tags: [knowcraft, rust, core, cli]
    related_skills: [knowcraft-gui-work, rust-pitfalls, coding-standards]
---

# knowcraft core / CLI 层改动

## When to Use

- 在 `crates/knowcraft-core` 加改业务动作、检索与索引、store 查询、workflow。
- 在 `crates/knowcraft-cli` 加改子命令、参数、`--help` 文本、`--json/--jsonl` 输出。
- 在 core 里生成或改写用户配置文件（桌面集成那套 `desktop_integration/`、写进 `~/.config/` 的东西）：
  先读「生成配置文件」与「坑」两节的硬规则。
- 不适用：GTK4 壳层改动 → `knowcraft-gui-work`。

## 顺序

1. 业务动作先落 core（`AGENTS.md`「动作先落 core，多壳复用」），CLI/GUI/MCP 只做薄壳；core 对外只
   `Result<_, Error>`，不 panic。
2. 定位既有实现：`rg -n '<子命令名>|<输出字段名>|<i18n 文案>' crates/knowcraft-cli/src crates/knowcraft-core/src`，
   别从类型名猜。
3. 改 store 查询时照抄同族函数的形状（见下节）。
4. 用户可见文本同步改：CLI 的 `long_about` 与参数 doc、README 对应小节。帮助文本里的数量词与枚举要一起
   改（「四类前缀」→「五类」、「仅 kind: 过滤时为空数组」→ 加上新条件），改完读回原文而不是只看 diff。
5. 验证见「验证」节。

## 检索链路（改查询语法 / 过滤条件）

- 语法唯一解析点：`core/src/search.rs::parse()` 与 `ParsedQuery`。CLI（`knowcraft-cli/src/main.rs` 的
  `Cmd::Search` 分支）与 GUI（`knowcraft/src/knowledge.rs`）都把原始查询串交给 core，所以新增一个前缀
  只改 core 的解析，GUI 搜索框同时生效——不要为它另加壳层入口，除非用户点名要。
- 与词 AND 的全局过滤（`kind:`、`exts:` 这类）在 `search()` 里对候选集 `intersect`。**新条件必须同时
  加进「空查询提前返回」的判据**，否则只给过滤条件时返回空。过滤只在候选阶段做（走 store/SQL），
  不要在 `ranked.truncate(limit)` 之后做内存过滤——那会把 `--limit` 从「结果条数」变成「扫描上限」。
- store 侧取 id 的查询命名 `document_ids_by_<条件>`，返回「`lifecycle <> 'trashed'` + `ORDER BY title`
  + `LIMIT`」的 id 列表；变长条件用 `vec![条件片段; n].join(" OR ")` 配 `rusqlite::params_from_iter(values)`
  （`documents_by_ids` 的既有范式），单值条件用 `params![]`。
- 比较一律 `lower(...)`（`document_ids_by_kind` / `_by_name` 都是这个口径），LIKE 的值过 `escape_like`。
- 按文件名/扩展名一类条件要同时看 `original_name` 与 `path`：归档文档在 `archived/` 下是 UUID 文件名，
  真实名字只留在 `original_name` 里；登记时就已经是 UUID 名的存量文档两侧都没有扩展名，这类过滤不到，
  要在报告里说明。

## 配置项与索引/登记排除（settings.toml）

- 配置分层：core 只读 `settings.toml` 顶层（`data_dir`、`ai`），GUI 偏好全在 `[gui]` 表，GUI 保存按
  dirty key 合并写盘（`crates/knowcraft/src/ui/preferences/persistence.rs`），不会动顶层键，所以 core 新增顶层键与 GUI
  偏好可以共存。
- 新增 core 顶层键必须同时加进 `migrate_config` 的搬键白名单（过滤 `data_dir`/`ai`/`MIGRATED_KEY`
  的那处 `.filter(|key| ...)`）：迁移会把未知顶层键搬进 `[gui]`，漏了它，尚未迁移过的旧文件在首次迁移
  时把这个键静默搬走。
- 不要在热路径上调 `Config::load()`：它顺带读写 `data_dir/.token`。给顶层键写一个只解析该键的轻量
  函数，并在调用侧加短 TTL 缓存（进程内 `Mutex<Option<(.., Instant, Arc<T>)>>`），避免每条文件事件
  都读盘。
- 隐藏路径判定有两条链：`indexer::is_indexable`（非回收站 + 非隐藏）只被重建、增量索引与 reconcile
  使用；登记写入链（`fileops::record_create_inner` → `register_document`）
  不调它。只改索引侧会让记录进库的内容不入索引，改判定要两条链一起改。
- 登记入口不止 watcher 那条：`FileOps::create`、`touch`、`import_one`、`register_locked`、`record_*`
  各自直接调 `register_document`，新增「拒绝 / 跳过」判定要逐个入口加（`rg -n 'register_document\('`），
  只加 watcher 路径会让 `kc add`、`kc touch`、GUI 新建直接绕过。分两档行为：自动链路（watcher、索引）
  静默跳过并清掉该路径的旧记录，显式命令返回 `Err` 且文案带上路径。
- 排除/清理的删除范围只含 DB 行与索引条目，**不删磁盘文件**：`.git` 这类被排除内容是用户数据，
  用例里要写一条「文件仍在」的断言钉住它。
- 排除清单与判定在 `core/src/exclusions.rs`（`BUILTIN_INDEX_EXCLUSIONS` 内置项 + 用户项，
  `IndexExclusions::current(data_dir)` 带 1 秒 TTL 缓存）。GUI 全局搜索的剪枝
  （`crates/knowcraft/src/services/search/walk.rs::build_root_overrides`）引用同一份常量，
  不要在壳层另抄一份清单。
- `OverrideBuilder::add` 的 `!` 前缀表示排除（与 gitignore 语义相反），无 `!` 是白名单；
  允许用户手写的模式要由代码统一补 `!`，否则一条裸模式会变成「除它以外全排」。
- **`Override::matched()` 只匹配单条路径，不回溯父目录**——目录剪枝是 walker 干的。自己写判定必须
  自己走祖先链（`path.ancestors()` 到 data_dir 为止，祖先按目录判定），否则 `**/.git/` 只命中目录本身，
  目录里的文件全部漏掉，症状是「用例里排除不生效」。
- 隐藏判定不要用在移动与回收站链路上：`.trash` 本身是隐藏路径，`record_move_inner` 的目标端若按
  「隐藏或命中排除」判，移入回收站会被当成移出知识库、记录被删，既有回收站用例直接变红。那一处只按
  排除规则判，隐藏判定留给登记入口。
- 改 core 函数签名先列全调用点：`rg -n '<fn 名>\(' crates --glob '!crates/vendor'`。`cleanup_documents`
  这类函数在 GUI（`src/knowledge.rs`）、CLI（`knowcraft-cli/src/main.rs`）与 `core/tests/` 下都有调用点。

### 测试注入

- 集成测试（`core/tests/*.rs`）是独立 crate，`#[cfg(test)]` 对它们不生效：给组件留测试注入点必须
  无条件 `pub`（如 `pub fn set_exclusions(&mut self, ..)`），并注明生产调用方不用它。
- 不要在集成测试里用进程环境变量注入配置：同一测试文件内的用例并行执行，设变量会互相干扰。
  把依赖作为参数或 `pub` setter 传进去。

## 排除规则（index_exclusions）

- 判定入口是 `core/src/exclusions.rs::IndexExclusions`。内置清单 `BUILTIN_INDEX_EXCLUSIONS` 里的 glob
  全部以 `!` 开头：`ignore::overrides` 的约定与 gitignore 相反，`!` 表示排除、不带 `!` 表示白名单。
  用户项一律补 `!` 再交给 `OverrideBuilder`，否则用户写 `target` 会把整棵树变成白名单。
- `Override::matched()` 只做单路径匹配，**不回溯父目录**（目录剪枝是 walker 的职责）。判一个文件是否
  在 `.git` 下，必须自己遍历 `path.ancestors()` 到 data_dir 为止，否则 `!**/.git/` 只命中目录本身。
- 入库判定是 `FileOps::is_ignored`（隐藏路径或命中排除规则）。新增「哪些路径不入库」类判定时，光改
  `record_create_inner` 一类自动入口不够：`create`、`touch`、`import_one` 三个用户入口直接调
  `register_document`，会绕过判定。反例：`registered_or_register`（`purge_file` 内部用）不能加判定，
  否则回收站清理会因路径隐藏而失败。
- `record_move_inner` 的目标端只用排除规则、不用隐藏判定：回收站 `.trash` 本身是隐藏路径，但记录要按
  `lifecycle = trashed` 保留。
- `Store` 不带 data_dir，需要 data_dir 的函数（如 `cleanup_documents`）只能加参数；它现为
  `(store, index, exclusions, on_progress)`，调用点含 GUI、CLI 与两个测试文件。

## 写路径只登记不建索引

- 登记、新建、复制、移动、改名都不同步建索引：它们只落记录（`index_status` 保持 `pending`），索引由
  `IndexMaintenance` 增量补建（`kc index`，或 GUI 空闲索引）。唯一同步建索引的入口是
  `FileOps::import_all(.., index = true)`，供 `kc add --index` 使用。
- 所以「记录进库后 `kc search` 搜不到」是设计行为，不是 bug；改登记链时不要再把同步索引加回去。
- 需要索引一致性的用例要在断言前显式跑一次增量索引（`core/tests/fileops.rs` 与 `tests/watcher.rs` 各自
  有一个 `reindex` 夹具函数），别依赖写路径顺手建索引。
- 移动/改名/归档后索引条目里的 `path` 快照会滞后（不再重建）；搜索按 `document_id` 回查数据库，路径显示
  仍正确，别把它当 bug 修。

## 坑

- 给 `ParsedQuery` 这类结构加 pub 字段前，先 `rg -n '<Struct> \{' crates` 列全字面量构造点（本仓搜索
  结构只有 core 自己构造，GUI 不受影响）。
- `parse()` 按空白切 token：参数值里带空格会被拆成独立裸词（`exts:pdf, md` 里的 `md` 变成普通检索词）。
  要支持带空格的取值得改 token 化，属于新需求，先问；不改就用一条用例把当前行为钉住，并在报告里点明。
- 输出字段增删要同步 `--json`、`--jsonl` 两条路径与 README 里的字段清单。
- 帮助文本里的 `\n` 只有一层转义，`patch` 报 `Non-exact match` 后读回原文（见 `rust-pitfalls` 规则 11）。
- 动 pub 枚举（`Component`、`MessageCode` 这类）的变体前，先全仓列穷尽匹配点：
  `rg -n '<Enum>::' crates --glob '!crates/vendor'`。GUI 侧也有一份穷尽 `match`（文案出口在
  `crates/knowcraft/src/ui/settings/integrations.rs::desktop_message_text`），漏了它 core/cli 照样编过、
  GUI 报 E0004。收尾必须构建 `cargo build -p knowcraft`，不能只构建 core + cli。
- code 生成 TOML 时不要手拼嵌套引号：外层用双引号定界、值里再出现双引号，必须用 TOML 字面串
  （`pre_hook = 'mkdir -p "${XDG_CONFIG_HOME:-$HOME/.config}/x"'`）或 `\"` 转义。漏转义生成的文件在第二个
  `"` 处截断、紧随的 `$` 报 syntax error，**整个配置文件被判非法**（消费方往往整份丢弃，不只是丢这一项）。
  用例里加 `toml::from_str::<toml::Value>(&contents)` 断言——只断言 `contains("pre_hook = ")` 抓不到这种坏串。
- `desktop_integration::context::atomic_write` 是同目录临时文件 + `fs::rename`：目标若是软链（dot-files/stow
  常把 `~/.config/<app>` 整目录或单个文件做成软链），rename 会把软链替换成普通文件，软链就此消失且卸载也
  还原不回来。写用户配置前先 `fs::canonicalize` 解析真实文件（不存在时按原路径），卸载时不要删软链背后的
  文件。
- 批量替换调用点用 `replace_all` 时要复查次数：同一前缀会连本轮新加的用例一起替换，出现重复实参这类
  编译错误；替换后 `grep -c '<被替换文本>'` 数一遍再编译。
- 改动把既有规则反转时（例如隐藏记录从「保留」改为「删除」），只看新增用例会漏掉钉住旧行为的既有
  用例；先把要改断言的用例一起找出来，再跑整个测试文件：`rg -n '<旧行为关键词>' crates/knowcraft-core/tests`。
- 隔离探针用 `env VAR=... cmd` 前缀，不要 `export`：终端会话跨调用持久，一次 `export XDG_CONFIG_HOME=<scratch>`
  会让后续每条「读真实环境」的命令静默指向 scratch，据此得出的结论是错的。要 export 就在同一轮用完后
  `unset` 并复验一次。

## 验证

- 编译：`cargo build -p knowcraft-core -p knowcraft-cli`；改了 core 的 pub API 再加 `-p knowcraft`
  确认壳层仍编译。一律后台 + `notify_on_complete`，显式传 `workdir`（单个 crate 也要数分钟）。
- 相关用例：`TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --lib <模块名> -j 1`。
  TMPDIR 必须是非隐藏目录（含隐藏分量的路径会让检索/索引夹具被 `is_hidden_path` 丢掉，表现为结果为空），
  `-j 1` 防并行链接 OOM。
- 不跑全量测试，不跑也不构建 GUI crate 的测试目标（SOUL 红线；GUI 侧见 `knowcraft-gui-work`）。
- 用例输出用管道截断时（`... 2>&1 | tail -30`）要单独取退出码，否则 cargo 的失败被 `tail` 的成功码掩盖、
  后续命令照样往下跑。本机 shell 是 zsh，写 `$pipestatus[1]`；`${PIPESTATUS[0]}` 在 zsh 下展开为空，
  看起来「没有退出码」而不是报错。
- 改了 `--help` 文本要真读一次输出（`./target/debug/kc <sub> --help`）：编译通过不算过关。
- 不在仓库里跑 `rustfmt` / `cargo fmt`（用户明确叫停过）：仓库本身不是 rustfmt 干净的，`rustfmt <file>`
  还会顺着 `mod` 声明去格式化子模块，整仓 `cargo fmt` 会搅动无关文件。只对自己本轮新建的文件格式化，
  且动手前先问。
- 报「已起后台任务」前用 `process_manage list` 确认那条命令真发出去了：写完报告才发现没发出，等于编造工具事实，
  用户会当场抓出来。后台任务的结果只报输出里有的内容，不用「应该」「预期」补空白。

## 交叉引用

- 壳层接线、列表列宽、QA 场景：`knowcraft-gui-work`。
- Rust 转义 / rustfmt / 测试夹具的通用坑：`rust-pitfalls`。
