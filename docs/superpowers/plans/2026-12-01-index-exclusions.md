# 索引排除项实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or
> superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让 `settings.toml` 顶层 `index_exclusions` 与内置清单决定哪些路径不入库、不索引。

**Architecture:** core 新增 `exclusions` 模块封装 `ignore::overrides` 判定，配置由 `Config` 读写；
`FileOps`、`IndexMaintenance`、`cleanup` 三处调用同一判定。GUI 只经 core 接口读写配置。

**Tech Stack:** Rust 2021；knowcraft-core（rusqlite/tantivy/toml/新增 ignore）；GTK4。

**Spec:** `docs/superpowers/specs/2026-12-01-index-exclusions-design.md`

## Global Constraints

- core 对外只返 `Result<_, Error>`，不 panic；core 不依赖 GUI crate。
- 内置排除清单恒生效：用户列表只做追加，不能移除内置项。
- 用户输入按排除语义解释：core 构建 glob 时统一补 `!` 前缀，用户写成 `!` 开头时先剥掉。
- 判定只处理 `data_dir` 之下的路径；库外路径一律返回 false。
- 删除动作只删 DB 行与索引条目，绝不删磁盘文件。
- 配置写入经 `core/src/config.rs` 的 `edit_settings`（自带跨进程锁与软链解析）。
- i18n 键写入 `crates/knowcraft/data/locales/en.json` 与 `zh-CN.json`，按 ASCII 序插入，两文件键序一致。
- 编译验证一律后台执行：`cargo build -p knowcraft-core -p knowcraft-cli -p knowcraft`。
- core 用例：`TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --lib <模块> -j 1`。
- 不跑全量测试，不构建 GUI 测试目标；改完 core 必须构建 GUI 包确认编译。
- 提交与推送只在用户显式要求时执行；本计划的提交步骤默认跳过。
- 不在仓库里跑 `rustfmt` / `cargo fmt`。

## Review Focus

1. 用户把排除项写成白名单意图（`!**/drafts/` 或裸 `target`）：一律按排除处理，不出现「除它全排」。
2. GUI 与 core 同时写 `settings.toml`：`[gui]` 段与顶层 `index_exclusions` 互不覆盖。
3. 被排除目录里的文件在 GUI 里仍可浏览与预览，只是不入库。
4. `.git` 建在知识库根目录时行为不变（`Location::Other`，watcher 不监听）。
5. 大量 `.git` 变更：TTL 1 秒内不重复读 `settings.toml`，watcher 不被拖慢。

## Task 1: 配置读写（core）

**Files:**
- Modify: `crates/knowcraft-core/src/config.rs`（`Config` 与 `edit_settings` 调用；`migrate_config` 键白名单）
- Test: `crates/knowcraft-core/src/config.rs` 内嵌 `mod tests`

**Interfaces:**
- Produces:
  - `Config::index_exclusions() -> Result<Vec<String>>`
  - `Config::index_exclusions_at(path: &Path) -> Result<Vec<String>>`
  - `Config::persist_index_exclusions(items: &[String]) -> Result<()>`
  - `Config::persist_index_exclusions_at(path: &Path, items: &[String]) -> Result<()>`

- [ ] **Step 1: 写失败用例**

在 `config.rs` 的 `mod tests` 里加入三个用例：

```rust
#[test]
fn index_exclusions_round_trip_and_keep_other_keys() {
    let root = tempfile::tempdir().unwrap();
    let settings = root.path().join("settings.toml");
    fs::write(&settings, "data_dir = '/kept'\n[gui]\ntheme = 'dark'\n").unwrap();
    Config::persist_index_exclusions_at(&settings, &["**/drafts/".into()]).unwrap();
    assert_eq!(
        Config::index_exclusions_at(&settings).unwrap(),
        vec!["**/drafts/".to_string()]
    );
    let table: toml::Table = toml::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(table["data_dir"].as_str(), Some("/kept"));
    assert_eq!(table["gui"]["theme"].as_str(), Some("dark"));
}

#[test]
fn index_exclusions_ignore_non_string_entries() {
    let root = tempfile::tempdir().unwrap();
    let settings = root.path().join("settings.toml");
    fs::write(&settings, "index_exclusions = [1, \"a\", true]\n").unwrap();
    assert_eq!(Config::index_exclusions_at(&settings).unwrap(), vec!["a".to_string()]);
}

#[test]
fn migration_keeps_index_exclusions_at_top_level() {
    let root = tempfile::tempdir().unwrap();
    let settings = root.path().join("settings.toml");
    let legacy = root.path().join("config.toml");
    fs::write(&settings, "index_exclusions = [\"**/drafts/\"]\ntheme = 'dark'\n").unwrap();
    fs::write(&legacy, "data_dir = '/old'\n").unwrap();
    migrate_config(&settings, &legacy).unwrap();
    let table: toml::Table = toml::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(table["index_exclusions"][0].as_str(), Some("**/drafts/"));
    assert_eq!(table["gui"]["theme"].as_str(), Some("dark"));
}
```

- [ ] **Step 2: 跑用例确认失败**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --lib config:: -j 1`
Expected: 编译失败，`persist_index_exclusions_at` 不存在。

- [ ] **Step 3: 实现读写**

四个接口都用 `edit_settings`：`_at` 变体接收路径，非 `_at` 变体传 `Self::settings_path()`。
写入时把 `items` 逐项过一遍过滤（非空、无 NUL），序列化为 `toml::Value::Array`，
空数组时仍写下该键（保留空列表语义）。读取时取顶层键，非数组按空数组处理，
数组内非字符串元素跳过。

把 `Config::settings_path` 从私有改成 `pub(crate)`，供 `exclusions` 模块拼设置文件路径
（Task 2 依赖它），不要改它的行为。

同时把 `migrate_config` 里搬键的白名单加上该键名：

```rust
.filter(|key| !matches!(key.as_str(), "data_dir" | "ai" | "index_exclusions" | MIGRATED_KEY))
```

- [ ] **Step 4: 跑用例确认通过**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --lib config:: -j 1`
Expected: PASS，且既有 config 用例全绿。

## Task 2: 排除判定模块（core）

**Files:**
- Create: `crates/knowcraft-core/src/exclusions.rs`
- Modify: `crates/knowcraft-core/Cargo.toml`（加 `ignore = "0.4"`）
- Modify: `crates/knowcraft-core/src/lib.rs`（`pub mod exclusions;`）
- Test: `crates/knowcraft-core/tests/exclusions.rs`

**Interfaces:**
- Consumes: `Config::index_exclusions_at(path)`（Task 1）
- Produces:
  - `BUILTIN_INDEX_EXCLUSIONS: [&str; 15]`
  - `IndexExclusions::from_settings(settings: &Path, data_dir: &Path) -> IndexExclusions`
  - `IndexExclusions::current(data_dir: &Path) -> Arc<IndexExclusions>`
  - `IndexExclusions::is_excluded(&self, path: &Path, is_dir: bool) -> bool`

- [ ] **Step 1: 写失败用例**

新建 `crates/knowcraft-core/tests/exclusions.rs`，夹具建临时目录当 `data_dir`，
`settings.toml` 与 `data_dir` 同级另放：

```rust
#[test]
fn builtin_list_excludes_git_and_tool_caches() {
    let (data_dir, settings) = fixture(&[]);
    let exclusions = IndexExclusions::from_settings(&settings, &data_dir);
    for path in ["library/repo/.git/config", "library/repo/node_modules/a.js"] {
        assert!(exclusions.is_excluded(&data_dir.join(path), false), "{path}");
        assert!(exclusions.is_excluded(&data_dir.join(path), true), "{path}");
    }
    assert!(exclusions.is_excluded(&data_dir.join("library/repo/target/a"), false));
}

#[test]
fn user_entries_exclude_even_without_bang_prefix() {
    let (data_dir, settings) = fixture(&["**/drafts/", "!**/scratch/"]);
    let exclusions = IndexExclusions::from_settings(&settings, &data_dir);
    assert!(exclusions.is_excluded(&data_dir.join("notes/drafts/a.md"), false));
    assert!(exclusions.is_excluded(&data_dir.join("notes/scratch/a.md"), false));
    assert!(!exclusions.is_excluded(&data_dir.join("notes/keep.md"), false));
}

#[test]
fn invalid_glob_is_skipped_and_others_still_apply() {
    let (data_dir, settings) = fixture(&["[", "**/drafts/"]);
    let exclusions = IndexExclusions::from_settings(&settings, &data_dir);
    assert!(exclusions.is_excluded(&data_dir.join("notes/drafts/a.md"), false));
    assert!(!exclusions.is_excluded(&data_dir.join("notes/keep.md"), false));
}

#[test]
fn paths_outside_the_data_dir_are_never_excluded() {
    let (data_dir, settings) = fixture(&[]);
    let exclusions = IndexExclusions::from_settings(&settings, &data_dir);
    assert!(!exclusions.is_excluded(Path::new("/tmp/elsewhere/.git/config"), false));
}

#[test]
fn current_reuses_the_cached_collection() {
    let (data_dir, _) = fixture(&[]);
    let first = IndexExclusions::current(&data_dir);
    let second = IndexExclusions::current(&data_dir);
    assert!(Arc::ptr_eq(&first, &second));
}
```

`fixture(entries)` 用 `tempfile::tempdir()` 建 `<root>/Knowledge` 作 data_dir，
`<root>/settings.toml` 写入 `index_exclusions = [...]`，返回两者。

- [ ] **Step 2: 跑用例确认失败**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test exclusions -j 1`
Expected: 编译失败，`exclusions` 模块不存在。

- [ ] **Step 3: 实现模块**

`BUILTIN_INDEX_EXCLUSIONS` 取 `crates/knowcraft/src/services/search.rs:28` 的 14 条
加 `!**/.git/`，逐条照抄字符串。

`IndexExclusions` 持 `ignore::overrides::Override` 与 `PathBuf data_dir`：

- 构建：`OverrideBuilder::new(data_dir)`，先加内置项，再把用户项规范化后加 `!{item}`。
- 规范化：`trim()`；空项跳过；含 `\0` 跳过；剥离开头 `!`；`add` 返回 `Err` 时记日志跳过该项。
- `is_excluded`：`path.starts_with(&self.data_dir)` 为假时返回 false，否则
  `self.overrides.matched(path, is_dir).is_ignore()`。

进程内缓存：

```rust
static CACHE: Mutex<Option<(PathBuf, Instant, Arc<IndexExclusions>)>> = Mutex::new(None);
const CACHE_TTL: Duration = Duration::from_secs(1);
```

`current` 命中同一 `data_dir` 且年龄小于 TTL 时返回克隆，否则重建。设置文件路径走
`crate::config::settings_path()`（Task 1 里把该函数从私有改成 `pub(crate)`）；
不调 `Config::load`，后者会连带读写数据目录里的 `.token`，不适合放在 watcher 热路径。
读文件失败或解析失败时返回只含内置清单的集合，不返回错误。

测试注入一律用 `from_settings`，不依赖进程环境变量：集成测试是独立进程，
同文件内的用例并行执行，设 env 会互相干扰。

- [ ] **Step 4: 跑用例确认通过**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test exclusions -j 1`
Expected: 5 个用例 PASS。

## Task 3: 索引任务接线（core）

**Files:**
- Modify: `crates/knowcraft-core/src/index_maintenance.rs`（`run_incremental` 的候选过滤与 `orphans`；
  `run_rebuild` 的候选过滤）
- Test: `crates/knowcraft-core/tests/index_maintenance.rs`

**Interfaces:**
- Consumes: `IndexExclusions::current(data_dir)`（Task 2）
- Produces:
  - `IndexMaintenance` 构造时由 `data_dir` 取排除集合，候选与孤儿判定复用同一实例
  - `IndexMaintenance::set_exclusions(&mut self, exclusions: Arc<IndexExclusions>)` 供测试注入

- [ ] **Step 1: 写失败用例**

在既有 `index_maintenance.rs` 集成测试里追加：

```rust
#[test]
fn excluded_paths_leave_the_index_and_become_orphans() {
    // 夹具：data_dir 下 library/keep.md 与 library/drafts/hidden.md 均已登记并已索引，
    // settings.toml 写 index_exclusions = ["**/drafts/"]。
    // 夹具：IndexMaintenance::new(store, index, data_dir, lock) 之后
    // maintenance.set_exclusions(Arc::new(IndexExclusions::from_settings(&settings, &data_dir)));
    let report = maintenance
        .run(IndexRequest::Incremental { scope: IndexScope::All })
        .unwrap();
    assert_eq!(search_hits("hidden"), 0);
    assert_eq!(search_hits("keep"), 1);
    assert!(report.orphans_removed >= 1);
}

#[test]
fn rebuild_skips_excluded_paths() {
    // 同上夹具，跑 IndexRequest::Rebuild，断言索引里没有 drafts 下的文档。
}
```

- [ ] **Step 2: 跑用例确认失败**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test index_maintenance -j 1`
Expected: 两个用例失败，被排除文档仍在索引里。

- [ ] **Step 3: 实现过滤**

`IndexMaintenance::new` 里取 `let exclusions = IndexExclusions::current(&data_dir);` 存字段
`exclusions: Arc<IndexExclusions>`，并加注入方法供集成测试使用（生产代码不调用）：

```rust
pub fn set_exclusions(&mut self, exclusions: Arc<IndexExclusions>)
```
候选与 `indexable_ids` 的过滤条件改为「`is_indexable(doc)` 且
`!exclusions.is_excluded(Path::new(&doc.path), false)`」；`run_rebuild` 的 `filter(is_indexable)`
改为同一组合闭包。`orphans()` 沿用 `indexable_ids`，被排除文档的索引条目自然成为孤儿。

- [ ] **Step 4: 跑用例确认通过**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test index_maintenance -j 1`
Expected: PASS，既有用例不回归。

## Task 4: 登记链路接线（core）

**Files:**
- Modify: `crates/knowcraft-core/src/fileops.rs`（`record_create_inner:891`、`record_copy_target:911`、
  `register_locked:305`、`record_move_inner:936`、`register_copy_target:1014`）
- Test: `crates/knowcraft-core/tests/fileops.rs`

**Interfaces:**
- Consumes: `IndexExclusions::current(data_dir)`（Task 2）
- Produces:
  - `FileOps::is_ignored(&self, path: &Path, is_dir: bool) -> bool`（隐藏路径或命中排除规则）
  - `FileOps::purge_excluded(&self, path: &Path) -> Result<()>`（清掉该路径的旧记录与索引条目）
  - `FileOps::set_exclusions(&mut self, exclusions: Arc<IndexExclusions>)`（测试注入）

- [ ] **Step 1: 写失败用例**

在 `tests/fileops.rs` 追加：

```rust
#[test]
fn excluded_paths_are_not_registered() {
    // settings.toml 写 index_exclusions = ["**/drafts/"]；data_dir/library/drafts/a.md 已存在于磁盘。
    ops.record_create(&data_dir.join("library/drafts/a.md")).unwrap();
    assert!(store.find_by_path(path_str).unwrap().is_none());
}

#[test]
fn hidden_paths_are_not_registered() {
    ops.record_create(&data_dir.join("library/repo/.gitignore")).unwrap();
    assert!(store.find_by_path(path_str).unwrap().is_none());
}

#[test]
fn existing_records_under_excluded_paths_are_purged() {
    // 先在未被排除时登记 library/drafts/a.md，再改 settings.toml 排除 drafts/，
    // 触发一次 record_create 后记录消失。
    assert!(store.find_by_path(path_str).unwrap().is_none());
}

#[test]
fn register_rejects_excluded_paths() {
    assert!(ops.register(&data_dir.join("library/repo/.git/config")).is_err());
}
```

- [ ] **Step 2: 跑用例确认失败**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test fileops -j 1`
Expected: 四个用例失败，记录被建出或 `register` 返回 Ok。

- [ ] **Step 3: 实现判定与接线**

1. `FileOps` 构造时取 `let exclusions = IndexExclusions::current(&data_dir);` 存字段；
   `is_ignored(path, is_dir)` 为真当且仅当 `util::is_hidden_path(path)` 为真，
   或 `self.exclusions.is_excluded(path, is_dir)` 为真。
2. `record_create_inner` 开头：命中 `is_ignored(path, false)` 时先
   `purge_excluded(path)?`，再返回 `Ok(None)`。
3. `record_copy_target`、`register_copy_target`、`record_move_inner` 的目标端同判据：
   命中则 `purge_excluded(to)?` 并返回默认结果，不登记。
4. `register_locked` 在 `validate_inside` 之后加判定，命中返回
   `Error::FileOps(format!("path is excluded from the knowledge base: {}", path.display()))`。
5. `purge_excluded`：`find_by_path` 命中时先 `index.remove(doc.id)?`，
   再 `store.delete_document(doc.id)?`；
   `lifecycle == "trashed"` 的记录不动，与 `record_remove` 保持一致。
6. `pub fn set_exclusions(&mut self, exclusions: Arc<IndexExclusions>)` 供集成测试注入；
   `#[cfg(test)]` 对集成测试无效（测试是独立 crate），所以它必须无条件 `pub`，生产代码不调用。

- [ ] **Step 4: 跑用例确认通过**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test fileops -j 1`
Expected: PASS，既有用例不回归。

## Task 5: cleanup 接线（core）

**Files:**
- Modify: `crates/knowcraft-core/src/cleanup.rs`（`cleanup_documents:50`）
- Test: `crates/knowcraft-core/tests/cleanup.rs`

**Interfaces:**
- Consumes: `IndexExclusions::current(data_dir)`（Task 2）
- Produces: `cleanup_documents` 增加删除判据，不新增参数。

- [ ] **Step 1: 写失败用例**

```rust
#[test]
fn cleanup_removes_records_under_excluded_and_hidden_paths() {
    // 登记 library/repo/.git/config 与 library/drafts/a.md（绕过 fileops 直接写 store 亦可），
    // 磁盘文件建出来；settings.toml 排除 drafts/。
    let report = cleanup_documents(&store, &index, &exclusions, |_| {}).unwrap();
    assert!(store.find_by_path(path_str).unwrap().is_none());
    assert!(data_dir.join("library/drafts/a.md").exists(), "磁盘文件必须保留");
    assert_eq!(search_hits("drafts"), 0);
}

#[test]
fn cleanup_keeps_trashed_records() {
    // 同上，但记录 lifecycle = trashed，断言记录仍在。
}
```

- [ ] **Step 2: 跑用例确认失败**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test cleanup -j 1`
Expected: 前一个用例失败，被排除记录仍在库里。

- [ ] **Step 3: 实现判据**

`Store` 只持 `conn`，取不到 data_dir，所以给函数加参数：

```rust
pub fn cleanup_documents(
    store: &Store,
    index: &Index,
    exclusions: &IndexExclusions,
    on_progress: impl FnMut(&CleanupProgress),
) -> Result<CleanupReport>
```

调用点共四处：`crates/knowcraft/src/knowledge.rs:532`、
`crates/knowcraft-cli/src/main.rs:1186`、
`crates/knowcraft-core/tests/trash.rs:155`、
`crates/knowcraft-core/tests/cleanup.rs`（内 6 处）。
生产两处传 `&IndexExclusions::current(&data_dir)`，测试传 `IndexExclusions::from_settings(...)`。
过滤链改为：

```rust
.filter(|d| d.lifecycle != "trashed")
.filter(|d| {
    let path = Path::new(&d.path);
    !crate::util::is_hidden_path(path) && !exclusions.is_excluded(path, false)
})
```

改为收集「不存在、隐藏、被排除」三类 id 一起删除，并保持「先移索引、再删 DB 行」的顺序。

- [ ] **Step 4: 跑用例确认通过**

Run: `TMPDIR=$HOME/kc-test-tmp cargo test -p knowcraft-core --test cleanup -j 1`
Expected: PASS。

## Task 6: GUI 复用 core 清单

**Files:**
- Modify: `crates/knowcraft/src/services/search.rs:28`（删 `GENERATED_TREE_GLOBS`）
- Modify: `crates/knowcraft/src/services/search/walk.rs:34`（`build_root_overrides` 改用 core 常量）
- Test: `crates/knowcraft/src/services/search/tests/`（既有 prune 用例）

**Interfaces:**
- Consumes: `knowcraft_core::exclusions::BUILTIN_INDEX_EXCLUSIONS`（Task 2）

- [ ] **Step 1: 跑既有用例确认基线**

Run: `cargo test -p knowcraft --lib services::search -- --list 2>&1 | tail -20`
只列用例名，不跑测试目标（SOUL 红线）；记下 `generated_tree` / `prune` 相关的用例名。

- [ ] **Step 2: 替换常量**

删掉 GUI 的 14 条常量，`build_root_overrides` 遍历 `BUILTIN_INDEX_EXCLUSIONS`，
行为与字符串逐条一致（core 常量含 `!**/.git/`，对全局搜索多排除 `.git`，与 spec 一致）。

- [ ] **Step 3: 构建确认编译**

Run: `cargo build -p knowcraft`（后台）
Expected: 编译通过。

- [ ] **Step 4: 手工核对**

打开全局搜索，确认 `.git` 不再出现在结果里，`node_modules`、`target` 仍被剪枝。

## Task 7: GUI 设置页新节

**Files:**
- Modify: `crates/knowcraft/src/ui/settings/exclusions.rs`（新增 `index_exclusions_control`）
- Modify: `crates/knowcraft/src/ui/settings/general.rs:319`（在全局搜索排除项之后挂载）
- Modify: `crates/knowcraft/data/locales/en.json`、`zh-CN.json`
- Test: `crates/knowcraft/src/ui/settings/exclusions/tests.rs`

**Interfaces:**
- Consumes: `Config::index_exclusions()` / `Config::persist_index_exclusions()`（Task 1）
- Produces: `pub(super) fn index_exclusions_control() -> gtk::Box`

- [ ] **Step 1: 写失败用例**

在 `exclusions/tests.rs` 追加：构造控件后断言列表行的渲染函数对空列表显示空状态文案、
对 `["**/drafts/"]` 渲染一行；校验函数对 `""`、`"a\0b"`、重复项返回 Err。

- [ ] **Step 2: 实现控件**

把同文件的行渲染抽出为 `render_rows(container, items: Vec<String>, on_remove: impl Fn(String))`，
现有 `render_exclusion_rows` 改为调用它；新控件按同一形状构建，数据源换成
`Config::index_exclusions()` 与 `Config::persist_index_exclusions()`；
写失败时用 `crate::ui::modal::show_error_dialog`。空状态文案说明内置项恒生效、
此处只填额外项、写法为 glob，并指向「全局搜索排除项」作为参照。

- [ ] **Step 3: 挂载与 i18n**

`general.rs:319` 之后加 `append_index_exclusions_option(&search);`，函数照
`append_search_exclusions_option:411` 的形状写（含 `settings-exclusions-row` 与垂直布局）。

新增 i18n 键（ASCII 序插入，两文件同序）：
`Index exclusions`、`Exclude files and folders from indexing by name or glob pattern.`、
`Index exclusion`、`Folder name or glob pattern, e.g. **/drafts/`、
`No custom index exclusions. git internals and common tool caches are excluded automatically.`、
`settings_keywords.index-exclusions`。

- [ ] **Step 4: 构建与手工核对**

Run: `cargo build -p knowcraft`（后台）
Expected: 编译通过。手工：设置页增删一项 → 1 秒后在 `library/<name>/` 新建文件不入库；
`kc status` 里无新记录；zh-CN 界面文案齐备。

## Self-Review 记录

- spec 七条目标逐条对应：目标 1 → Task 1；目标 2 → Task 3、4、5；目标 3 → Task 2；
  目标 4 → Task 4；目标 5 → Task 5；目标 6 → Task 4（隐藏判定并入 `is_ignored`）；
  目标 7 → Task 7。
- 类型与命名一致性：`IndexExclusions::current(&Path)`、`is_excluded(&Path, bool)`、
  `FileOps::is_ignored`、`purge_excluded` 在 Task 2、3、4、5 中同名同签名。
- 行宽与图：本文档未画图；判定链路的图在 spec 里。
- 未覆盖项：GUI 常量替换（Task 6）只做等价搬运，不含行为新增。
