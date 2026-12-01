# 索引排除项设计

日期：2026-12-01。路径基准：core 侧写作 `core/`，GUI 侧写作 `crates/knowcraft/`。

## 背景与目标

知识库内可以放 git 仓库来管理读书笔记。git 会频繁写入 `.git/` 下的对象、索引与日志，
这些文件没有检索价值。

现状有两条互相矛盾的链路：

- 索引链路只用 `core/src/indexer.rs:31` 的 `is_indexable`，判据是非回收站且非隐藏路径，
  `.git/**` 不进 tantivy。
- 登记链路是 GUI watcher 收到事件后走 `core/src/fileops.rs:891` 的 `record_create_inner`，
  该函数只按路径前缀判归属（`core/src/location.rs:20`），不判隐藏路径，
  于是 `.git/**` 每个文件都会在 `documents` 表建记录，并由 `core/src/fileops.rs:1056`
  写进索引。

仓库建在知识库根目录时 `.git` 落在 `Location::Other`，不登记，watcher 也不监听根目录，
问题不出现；建在 `inbox/`、`library/`、`notes/`、`captures/` 之下时才出现。

GUI 已有的「全局搜索排除项」存在 `settings.toml` 的 `[gui]` 表，core 读不到，
且只作用于全局搜索的目录遍历（`crates/knowcraft/src/services/search/directory.rs:69`），
与索引、登记无关。

目标，每条可判定：

1. `settings.toml` 顶层新增 `index_exclusions`，core 读取并写回。
2. 命中排除规则的路径不建 `documents` 记录、不进 tantivy，不出现在 GUI 列表与搜索。
3. 内置排除规则始终生效，用户列表只做追加，不能移除内置项。
4. `kc register` 对排除路径报错退出。
5. `kc cleanup` 删除排除路径的存量记录，不删磁盘文件。
6. 登记层与索引层对隐藏路径的判定一致。
7. GUI 设置页在「全局搜索排除项」下方提供编辑入口，改完 1 秒内生效。

## 非目标 / 反目标

- 不改「全局搜索排除项」的语义、数据与 UI 位置，两者是独立列表。
- 不改 GUI 全局搜索的遍历实现，`GENERATED_TREE_GLOBS` 只改为引用 core 常量。
- 不给排除项加「只挡索引」或「只挡登记」的粒度开关。
- 不解析 `.gitignore`，不跟随 git 的忽略规则。
- 不改归档、回收站、恢复的既有语义。
- 不新增 CLI 子命令。

## 约束

- core 对外只返 `Result<_, Error>`，不 panic。
- 所有写入经 `data_dir/.write.lock` 串行（`docs/adr/0001`）。
- core 不依赖 GUI crate；GUI 依赖 core，读写配置必须经 core 的接口。
- i18n 文案同步 `crates/knowcraft/data/locales/` 下 zh-CN 与 en，zh-CN 键序与 en 一致。
- 排除判定只判路径，不读文件内容，不做网络访问。

## 方案

### 方案 A：复用 `ignore::overrides`（选定）

core 新增依赖 `ignore = "0.4"`，与 GUI 现有的 `ignore = "0.4.23"` 对齐。
排除集合由 `OverrideBuilder` 构建，判定调用 `Override::matched(path, is_dir)`。
内置清单从 GUI 的 `GENERATED_TREE_GLOBS`（`crates/knowcraft/src/services/search.rs:28`）
搬入 core 常量，GUI 改为引用它，两份清单不会再漂移。

`ignore` 的 override 语义已核实（`ignore-0.4.34/src/overrides.rs` 的 `add` 文档）：
以 `!` 开头的 glob 表示排除，不带 `!` 的表示白名单。

复用分析：复用 GUI 已用的 `ignore::overrides` 与那份 14 条清单，
core 新增一个集合类型与判定函数，不写 glob 匹配。
新增代码量：约 120 行，其中测试约 60 行。

### 方案 B：core 自写 glob 匹配

core 不引依赖，手写 `**` 与目录尾斜杠的匹配。

不复用的理由：需要自己实现与 `ignore` 一致的嵌套路径语义，
`.cargo/registry/` 这类模式容易与 GUI 行为漂移，且没有测试基线可借。
只有在拒绝新增依赖时选它。

### 选定与理由

选 A。判定语义与 GUI 全局搜索完全同源，一套清单两处使用，
新增代码集中在集合构建与接线，不引入自研匹配器。

读取路线选 core 自读加短 TTL 缓存，理由：不改 `FileOps`、`Watcher`、
`IndexMaintenance` 的构造签名与调用点，配置变更 1 秒内生效，
对本场景足够。

## 设计

### 数据模型

```mermaid
classDiagram
    class IndexExclusions {
        -overrides: Override
        +current() Arc~IndexExclusions~
        +is_excluded(path, is_dir) bool
    }
    class Config {
        +index_exclusions: Vec~String~
        +index_exclusions() Vec~String~
        +persist_index_exclusions(items)
    }
    class FileOps
    class IndexMaintenance
    class Cleanup
    IndexExclusions --> Config : 读 settings.toml 顶层键
    FileOps ..> IndexExclusions : 登记判定
    IndexMaintenance ..> IndexExclusions : 候选与孤儿判定
    Cleanup ..> IndexExclusions : 存量删除判定
```

读图：`IndexExclusions` 是唯一判定入口，三处调用方各自取
`IndexExclusions::current()`，不持有配置句柄。

新增文件 `core/src/exclusions.rs`：

- `BUILTIN_INDEX_EXCLUSIONS: [&str; 15]`：GUI 那 14 条，加 `!**/.git/`。
- `IndexExclusions { overrides: ignore::overrides::Override }`，
  root 取 `Config::default().data_dir`。
- `current() -> Arc<IndexExclusions>`：进程内缓存，TTL 1 秒。
- `is_excluded(&self, path: &Path, is_dir: bool) -> bool`。

crate 级缓存用 `std::sync::Mutex<Option<(Instant, Arc<IndexExclusions>)>>`，
不进任何结构体字段。

### 接口与契约

`IndexExclusions::current()`

- 返回进程内缓存的集合；缓存年龄超过 1 秒时重读一次 `settings.toml`。
- 读文件失败或解析失败时返内置清单，写一行日志，不返回错误。
- 库外路径不参与判定：`is_excluded` 先判 `path.starts_with(data_dir)`，为假直接返回 false。

`is_excluded(path, is_dir)`

- `is_dir` 由调用方传真实文件类型，供目录尾斜杠模式使用。
- 命中任一排除 glob 返回 true。

`Config::index_exclusions() -> Vec<String>`

- 读 `settings.toml` 顶层 `index_exclusions`，缺省为空数组。
- 元素类型非字符串时忽略该元素，不清空整个列表。

`Config::persist_index_exclusions(items: &[String]) -> Result<()>`

- 校验后写回顶层键，保留文件里其他段与其他键。
- 复用 `core/src/config.rs` 已有的 `edit_settings`，它带
  `lock_settings` 跨进程锁与软链解析。

用户输入规范化（core 侧收口，GUI 侧同规则先校验一遍）：

- 去首尾空白；空项跳过。
- 含 NUL 的项拒绝，返回错误文案。
- 以 `!` 开头的项剥掉 `!` 后按排除处理，避免误写成白名单。
- 其余项原样保留为 glob 模式，交给 `OverrideBuilder::add` 时统一补 `!` 前缀。
- 目录建议写成 `**/target/` 形式，写成 `**/target` 会同时命中同名文件。

这是我的判断：输入框语义固定为「排除模式」，与 gitignore 的写法相反，
理由是让用户写 `node_modules` 就得到排除，而不是把整棵树变成白名单。

### 主流程

```mermaid
flowchart TD
    A[watcher 事件 / kc register / 索引任务] --> B{路径在 data_dir 内}
    B -- 否 --> Z[照原行为]
    B -- 是 --> C{隐藏路径或命中排除规则}
    C -- 否 --> F[照原行为登记与索引]
    C -- 是 --> D[自动链路: 不建记录, 已有记录顺手清理]
    C -- 是 --> E[kc register: 报错退出]
    C -- 是 --> G[索引: 不进候选, 索引条目按孤儿移除]
    C -- 是 --> H[kc cleanup: 删除记录与索引条目]
```

接线点，全部落在 core：

1. `core/src/fileops.rs:891` `record_create_inner` 入口加判定，
   命中则不登记，并调用新函数 `purge_excluded(path)` 清掉该路径的旧记录与索引条目。
   判定同时覆盖隐藏路径（`util::is_hidden_path`）。
2. `record_copy_target`、`register_copy_target`、`record_move_inner` 的目标端
   加同一判定，命中则清目标端旧记录并不登记。
3. `register_locked`（`core/src/fileops.rs:305`，`kc register` 的入口）命中时返回
   `Error::FileOps`，文案指出路径命中排除项。
4. `core/src/index_maintenance.rs:126` 的 `indexable_ids` 与 `run_rebuild` 的候选
   过滤加上「未被排除」，`orphans()` 沿用同一集合，于是被排除文档的索引条目
   按孤儿移除，DB 记录保留。
5. `core/src/cleanup.rs:50` `cleanup_documents` 增加删除判据：隐藏路径或命中排除规则
   的记录一并删除（移除索引条目后删 DB 行）。`lifecycle = 'trashed'` 的记录保持原行为。

watcher 不需要改动：事件仍经 `FileOps` 落地，判定在 `FileOps` 内完成。

GUI 侧：

- 设置页在「全局搜索排除项」控件之后追加一节，控件形态照搬
  `crates/knowcraft/src/ui/settings/exclusions.rs`（输入框、Browse、Add、列表、行内删除）。
- 读写经 `knowcraft_core::config::Config` 的两个接口，不走 `[gui]` 偏好机制，
  因此 `crates/knowcraft/src/ui/preferences.rs` 的 `Preferences` 结构不变。
- 空状态文案说明内置项始终生效、此处只填额外项、写法为 glob，
  并指向「全局搜索排除项」作为用法参照。
- 不需要把变更推给 watcher，1 秒 TTL 自愈。

### 错误与边界

- `settings.toml` 不存在：内置清单生效，用户列表为空，不报错。
- 文件存在但 TOML 非法：用户列表按空处理并记日志，不 panic，不改写该文件。
- 用户项 glob 非法：`OverrideBuilder::add` 返回错误，跳过该项并记日志，其余项照常生效。
- 用户项含 NUL：GUI 侧即时报错；core 侧保存前再校验一次，返回错误。
- 排除路径下的文件已在 `documents` 里：由 watcher 事件或 `kc cleanup` 清掉，
  索引条目由索引流程或 cleanup 移除。
- 删除动作只删 DB 行与索引条目，绝不删磁盘文件，`.git` 内容属于用户数据。
- 多个进程各有缓存，读到的规则最多旧 1 秒，属于可接受窗口。
- 库外路径：`is_excluded` 直接返回 false，GUI 浏览库外目录的行为不变。

### 兼容与迁移

- `settings.toml` 新增顶层键，旧版本读不到也不受影响：
  core 只读 `data_dir` 与 `ai`，GUI 的偏好解析只取 `[gui]` 表。
- 旧版 GUI 保存偏好时按 dirty key 合并写盘（`persistence.rs:136`），
  不会动顶层键，两个进程可以共存。
- `core/src/config.rs:168` 的迁移键过滤要加入 `index_exclusions`，
  否则尚未迁移过的旧文件在首次迁移时会把该键搬进 `[gui]` 表。
- 存量记录不自动删。用户跑一次 `kc cleanup` 后，`.git/**` 的记录与索引条目消失。
- GUI 里已登记的 `.git/**` 条目在 cleanup 之前仍会出现在列表里，属于已知过渡状态。

## 复用分析

| 复用对象 | 用法 | 新增代码 |
|---|---|---|
| `ignore::overrides`（GUI 已用） | 排除集合的构建与匹配 | 不新增匹配器 |
| `GENERATED_TREE_GLOBS`（GUI） | 搬入 core 作内置清单，GUI 改引用 | 约 15 行常量 |
| `edit_settings`（core `config.rs`） | 写回顶层键，带锁与软链解析 | 不新增写盘路径 |
| `ui/settings/exclusions.rs` 控件 | 照搬到新节，改数据源 | 约 80 行 GUI |
| `util::is_hidden_path`（core） | 登记层复用同一隐藏判定 | 不新增判定 |

合计新增：core 约 120 行（含测试），GUI 约 120 行（含 i18n 键）。

## 验证方式

编译：`cargo build -p knowcraft-core -p knowcraft-cli -p knowcraft`，后台执行。

core 用例（`TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --lib <模块> -j 1`）：

| 用例 | 断言 |
|---|---|
| 内置清单命中 `.git` | `library/repo/.git/config` 判定为排除 |
| 内置清单命中 `target` | `library/repo/target/x.txt` 判定为排除 |
| 用户项不带 `!` | 用户填 `**/drafts/` 后该目录被排除 |
| 用户项写成白名单形式 | 用户填 `!**/drafts/` 后仍按排除处理 |
| 非法 glob | 跳过该项，其余项仍生效，不报错 |
| 库外路径 | `is_excluded` 返回 false |
| 显式登记 | `register` 对排除路径返回 `Err` |
| watcher 落地 | `record_create` 对排除路径不建记录 |
| 旧记录清理 | 已有记录在 watcher 事件后消失 |
| cleanup | 排除记录的 DB 行与索引条目被删，磁盘文件仍在 |
| 配置往返 | `persist_index_exclusions` 后读回一致，其他键未动 |

CLI 手工核对：`kc register <排除路径>` 报错退出；`kc cleanup` 后 `.git/**` 记录消失。

GUI 手工核对：设置页增删一项，1 秒后新建文件不再入库；zh-CN 与 en 文案齐备。

## 未决问题

- 用户项是否支持 `~` 与绝对路径。我的判断：不支持，一律按 data_dir 相对 glob 解释；
  若需要，后续单独加一轮。
- 内置清单是否要在 `kc status` 或设置页里列出。我的判断：本次不做，只写空状态提示。
- `GENERATED_TREE_GLOBS` 搬入 core 后，GUI 那处常量与测试如何调整，属于实施细节，
  由计划阶段决定，不改变本节的行为约定。
