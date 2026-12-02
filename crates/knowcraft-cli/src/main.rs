// SPDX-License-Identifier: MIT
//! knowcraft 命令行接口：操作 data_dir 中的核心知识库。
//!
//! 与 GUI/HTTP 共享 `knowcraft-core` 的写者路径（CLI 是当前唯一写者，持有
//! SQLite/tantivy 写权限）。子命令失败以非零退出码结束。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, Shell};

use knowcraft_core::desktop_integration::{
    self, Component, Error as DesktopError, ErrorCode, Message as DesktopMessage, MessageCode,
};
use knowcraft_core::fileops::{DeleteEntry, DeleteOutcome, FileOps, Imported, Touched};
use knowcraft_core::index::Index;
use knowcraft_core::index_maintenance::{IndexEvent, IndexMaintenance, IndexRequest, IndexScope};
use knowcraft_core::location::{resolve, Resolved};
use knowcraft_core::pdf_annotations::PdfAnnotations;
use knowcraft_core::store::Store;
use knowcraft_core::tags::Tags;
use knowcraft_core::workflow::Workflow;
use knowcraft_core::write_lock::WriteLock;

/// knowcraft 知识库命令行接口
#[derive(Parser)]
#[command(
    name = "kc",
    version = knowcraft_core::VERSION,
    long_about = "knowcraft 知识库命令行接口\n\n所有子命令作用于同一个数据目录：默认为 `~/Knowledge`，可用 \
        `KNOWCRAFT_DATA_DIR` 或 `~/.config/knowcraft/settings.toml` 覆盖；写入经该目录下的 \
        `.write.lock` 串行，失败以非零退出码结束。\n\n`ls`、`rm` 与 `index --path` 的路径参数支持 \
        `inbox:/`、`library:/`、`notes:/`、`captures:/`、`archived:/`、`root:/` 别名，\
        `trash:/` 指向回收站。其余命令把相对路径按当前工作目录解析为绝对路径。\n\n输出默认面向终端；`--json` 输出整个数组或对象，\
        `--jsonl` 每行一个对象，供脚本与 Emacs 消费。"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

/// `--limit` 允许的最大值；再大只会让 tantivy 一次性分配巨量内存。
const MAX_LIMIT: i64 = 10_000;

/// `search --json` 的输出契约；字段顺序即 JSON 键序。
#[derive(serde::Serialize)]
struct SearchHit {
    id: i64,
    path: String,
    title: String,
    snippet: String,
    tags: Vec<String>,
    types: Vec<String>,
}

/// `similar --json` 的输出契约；字段顺序即 JSON 键序。
#[derive(serde::Serialize)]
struct SimilarHit {
    path: String,
    title: String,
    score: f32,
}

fn source_name(source: knowcraft_core::search::Source) -> &'static str {
    match source {
        knowcraft_core::search::Source::Name => "name",
        knowcraft_core::search::Source::Tags => "tags",
        knowcraft_core::search::Source::Fts => "fts",
    }
}

#[derive(Subcommand)]
enum AnnotationsCmd {
    /// 列出某文档的注释：nm page kind note
    #[command(
        long_about = "列出某文档的注释：nm page kind note\n\n每行四个字段以空格分隔；note 为空时该字段留空。"
    )]
    List {
        /// 文档 id，取自 search 或 archive 的输出
        id: i64,
    },
    /// 扫描全部 PDF，把文件中的注释同步进数据库
    #[command(
        long_about = "扫描全部 PDF，把文件中的注释同步进数据库\n\n逐个 PDF 读取注释并写入，输出同步的条目总数。"
    )]
    Sync,
}

#[derive(Subcommand)]
enum TagsCmd {
    /// 从文档移除标签；标签无剩余引用时一并清理
    #[command(
        long_about = "从文档移除标签；标签无剩余引用时一并清理\n\n输出移除的关联数（removed）。"
    )]
    Remove {
        /// 文档 id，取自 search 或 archive 的输出
        id: i64,
        /// 要移除的标签名
        tag: String,
    },
}

#[derive(Subcommand)]
enum ActivateCmd {
    /// 触发桌面集成的 D-Bus 服务激活
    #[command(
        long_about = "触发桌面集成的 D-Bus 服务激活\n\n分量：portal、file-manager 或 all；省略时激活两者。默认随后重启当前会话总线上的 portal 前端，使其重新读取 portals.conf；这会关闭已打开的 portal 文件对话框。--no-frontend 只激活后端。"
    )]
    Dbus {
        /// 分量：portal、file-manager 或 all
        component: Option<String>,
        /// 只激活后端，不重启 portal 前端
        #[arg(long)]
        no_frontend: bool,
    },
}

#[derive(Subcommand)]
enum AiCmd {
    /// 准备 Hermes 默认 profile 的 API Server，必要时重启 Gateway
    #[command(
        long_about = "准备 Hermes 默认 profile 的 API Server；从 Gateway 外的终端运行，必要时重启 Gateway。"
    )]
    Prepare,
}

#[derive(Subcommand)]
enum RunCmd {
    /// 使用同目录的 knowcraft 在私有 D-Bus 会话中启动 GUI
    #[command(
        long_about = "在私有 D-Bus 会话启动 kc 同目录的 knowcraft。\n\n--ai 时读取 Hermes 的 API_SERVER_KEY 并设置 AI 相关环境变量，必须先运行 kc ai prepare；不带 --ai 时不读取任何 AI 配置，直接启动。"
    )]
    Gui {
        /// 设置 Hermes AI 相关环境变量；需要先运行 kc ai prepare
        #[arg(long)]
        ai: bool,
    },
}

#[derive(Subcommand)]
enum DocServerCmd {
    /// 启动文档查看服务
    #[command(
        long_about = "启动文档查看服务\n\n从 stdin 逐行读协议命令（open/renderpage/search 等），响应写 stdout，\
        quit 或 EOF 后退出；可选 ERROR-LOGFILE 参数把 stderr 追写到该文件（默认 /dev/null）。"
    )]
    Run {
        /// stderr 追写目标；省略时丢弃
        #[arg(value_name = "ERROR-LOGFILE")]
        error_log: Option<String>,
    },
    /// 列出服务支持的文档类型
    #[command(
        long_about = "列出服务支持的文档类型\n\n文本模式每行 `扩展名<TAB>后端`；`--json` 输出对象数组，\
        `--jsonl` 每行一个对象，字段为 extension 与 backend。后端取值 pdf、word、slides。"
    )]
    List {
        /// 输出 JSON 数组，供脚本与 Emacs 消费
        #[arg(long, conflicts_with = "jsonl")]
        json: bool,
        /// 每行输出一个 JSON 对象，适合流式消费
        #[arg(long, conflicts_with = "json")]
        jsonl: bool,
    },
}

#[derive(Subcommand)]
enum SendtoCmd {
    /// 列出可用插件：每行 id 与显示名
    #[command(
        long_about = "列出可用插件：每行 id 与显示名\n\n文本模式每行 `id<TAB>name`，无插件时无输出；`--json` 输出 id 与 name 的对象数\
        组。"
    )]
    List {
        /// 输出 JSON 数组，供脚本与 Emacs 消费
        #[arg(long)]
        json: bool,
    },
    /// 把文件发送给指定插件，自动选择唯一的发送动作
    #[command(
        long_about = "把文件发送给指定插件，自动选择唯一的发送动作\n\n`--plugin` 取自 `sendto list` 的第一列；路径必须已存在，按绝对路径传给插件。\
        \n\n输出 provider、action、accepted 与 total。"
    )]
    Send {
        /// 插件 id，取自 sendto list 的第一列
        #[arg(long)]
        plugin: String,
        /// 要发送的本地路径
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
}

#[derive(Subcommand)]
enum TrashCmd {
    /// 列出回收站条目：每行 uuid 与原路径，JSON 含标题
    #[command(
        long_about = "列出回收站条目：每行 uuid 与原路径，JSON 含标题\n\n原路径取自回收站记录的 `.trashinfo`，缺失时回退为回收站内路径。\
        `--json` 输出数组，`--jsonl` 每行一个对象，字段为 uuid、path 与 title。"
    )]
    List {
        /// 输出 JSON 数组，供脚本与 Emacs 消费
        #[arg(long, conflicts_with = "jsonl")]
        json: bool,
        /// 每行输出一个 JSON 对象，适合流式消费
        #[arg(long, conflicts_with = "json")]
        jsonl: bool,
    },
    /// 清空回收站：删除文件、记录与索引条目，不可恢复
    #[command(
        long_about = "清空回收站：删除文件、记录与索引条目，不可恢复\n\n`--yes` 跳过确认；终端下未传时提示 y/N，非终端未传时拒绝执行，避免脚本误删。\
        `--json` 输出 documents 与 files 计数，文本模式输出 emptied 计数。"
    )]
    Empty {
        /// 跳过交互确认；非终端环境必须显式传入
        #[arg(long)]
        yes: bool,
        /// 输出 JSON 对象，供脚本与 Emacs 消费
        #[arg(long)]
        json: bool,
    },
    /// 按 uuid 从回收站恢复
    #[command(long_about = "按 uuid 从回收站恢复\n\n按记录的原路径写回，输出 restored 的路径。")]
    Restore {
        /// 回收站条目 uuid，取自 trash list
        uuid: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

impl From<CompletionShell> for Shell {
    fn from(value: CompletionShell) -> Self {
        match value {
            CompletionShell::Bash => Shell::Bash,
            CompletionShell::Zsh => Shell::Zsh,
            CompletionShell::Fish => Shell::Fish,
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// 生成 shell 补全脚本，配合 `source <(kc init zsh)` 使用
    #[command(
        long_about = "生成 shell 补全脚本，配合 `source <(kc init <shell>)` 使用。\n\n支持 bash、zsh、fish 三种 shell。脚本直接输出到标准输出，无需连接知识库。"
    )]
    Init {
        /// 目标 shell：bash、zsh 或 fish
        shell: CompletionShell,
    },
    /// 全文搜索，返回命中的文档 id 与路径
    #[command(
        long_about = "全文搜索，返回命中的文档 id 与路径\n\n查询支持 name: 文件名子串、tags: 标签、kind: 文档类型、fts: 全文、exts: 扩展名五类\
        前缀。未指定来源的词同时匹配文件名、标签与全文，结果按文档去重后汇总；同一个词的多个来源取并集，空格分隔的多个词按 AND \
        组合。exts: 的值是扩展名，多个用逗号连接（exts:pdf,md），大小写不敏感、前导点可省，彼此取并集。--limit 为总上限，默认 50，0 与 -1 表示全部，上限 10000。\n\n文本模式每行输出“id 路径”，库内尚无已登记文档时报错；\
        --json 输出数组、--jsonl 逐行输出对象，字段均为 id、path、title、snippet、tags、types；types 记录命中来源，取值为 name、\
        tags、fts，仅 kind: 或 exts: 过滤时为空数组。"
    )]
    Search {
        /// 搜索查询，支持 name:/tags:/kind:/fts:/exts: 前缀
        query: String,
        /// 输出 JSON 数组，供脚本与 Emacs 消费
        #[arg(long, conflicts_with = "jsonl")]
        json: bool,
        /// 每行输出一个 JSON 对象，适合流式消费
        #[arg(long, conflicts_with = "json")]
        jsonl: bool,
        /// 结果上限；0 与 -1 表示全部
        #[arg(long, default_value_t = 50, allow_negative_numbers = true)]
        limit: i64,
    },
    /// 列出与给定文件内容相关的文档
    #[command(
        long_about = "列出与给定文件内容相关的已索引文档\n\n用 tantivy 相似度检索该文件标题与正文，返回最多 --limit 条（默认 5，上限 10000），排除文件自身。库外文件也可作为查询输入，但只有已索引的文档出现在结果里。\n\n文本模式每行输出“路径: 标题”；--json 输出数组、--jsonl 逐行输出对象，字段均为 path、title、score。"
    )]
    Similar {
        /// 要查询的文件路径
        path: PathBuf,
        /// 结果上限
        #[arg(long, default_value_t = 5)]
        limit: i64,
        /// 输出 JSON 数组，供脚本与 Emacs 消费
        #[arg(long, conflicts_with = "jsonl")]
        json: bool,
        /// 每行输出一个 JSON 对象，适合流式消费
        #[arg(long, conflicts_with = "json")]
        jsonl: bool,
    },
    /// 列出目录条目：已登记文档显示库内标题，未登记文件加标记
    #[command(
        long_about = "列出目录条目：已登记文档显示库内标题，未登记文件加标记\n\n省略目录时列出当前工作目录，路径支持 inbox:/ 等别名，trash:/ 列出回收站。\
        相对路径按当前工作目录显示，不在该目录下时保留绝对路径；未登记文件在文本模式追加 [unregistered]。\n\n--json 输出数组，\
        --jsonl 每行一个对象，字段为 path、title 与可选的 registered。"
    )]
    Ls {
        /// 目录；省略时使用当前工作目录
        dir: Option<PathBuf>,
        /// 输出 JSON 数组，供脚本与 Emacs 消费
        #[arg(long, conflicts_with = "jsonl")]
        json: bool,
        /// 每行输出一个 JSON 对象，适合流式消费
        #[arg(long, conflicts_with = "json")]
        jsonl: bool,
    },
    /// 查看数据目录、索引文档数与 inbox 计数
    #[command(
        long_about = "查看数据目录、索引文档数与 inbox 计数\n\n索引文档数统计 lifecycle 为 pending 与 archived 的已登记文档；\
        inbox 计数取自 inbox 目录。\n\n指定桌面集成分量时（desktop、portal、file-manager、noctalia）改为输出该分量的安装状态，\
        不打开数据库。\n\n--json 输出结构化对象，供脚本与 Emacs 消费。"
    )]
    Status {
        /// 桌面集成分量；省略时输出知识库状态
        component: Option<String>,
        /// 输出 JSON 对象，供脚本与 Emacs 消费
        #[arg(long)]
        json: bool,
    },
    /// 重建搜索索引；无参数增量，指定路径只重建范围内文档
    #[command(
        long_about = "重建搜索索引；无参数增量，指定路径只重建范围内文档\n\n默认扫描全部已登记文档，校验和未变的跳过；--reindex 丢弃现有索引后全量重建。\
        --path 只重建该文件或目录范围内的文档，必须位于数据目录内，支持 inbox:/ 等别名。--threads 指定正文提取的并行线程数，省略时用 \
        CPU 核心数。--verbose 逐文档输出完成状态。\n\n结束时输出 indexed、unchanged、skipped_unregistered、\
        missing、failed 与 orphans_removed 计数。"
    )]
    Index {
        /// 彻底重建整个索引，不能与路径同时使用
        #[arg(long, conflicts_with = "path")]
        reindex: bool,
        /// 只重建该文件或目录范围内的已登记文档；支持 inbox:/ 等别名
        path: Option<PathBuf>,
        /// 正文提取的并行线程数；省略时使用 CPU 核心数
        #[arg(long, value_parser = clap::value_parser!(std::num::NonZeroUsize))]
        threads: Option<std::num::NonZeroUsize>,
        /// 逐文档输出重建进展到 stdout，每个文件一行
        #[arg(long)]
        verbose: bool,
    },
    /// 清理数据库中文件已不存在的失效条目
    #[command(
        long_about = "清理数据库中文件已不存在的失效条目\n\n跳过隐藏路径与回收站条目，文件缺失的记录先从索引、再从数据库移除；随后与索引对账，清掉索引孤儿并为路径复用的条\
        目补建索引。\n\n终端下重绘扫描进度，非终端不输出。结束时输出 scanned、removed、index_removed 与 reindexed 计\
        数。"
    )]
    Cleanup,
    /// 迁移数据库 schema 并报告回填数量
    #[command(
        long_about = "迁移数据库 schema 并报告回填数量\n\n打开数据库时执行迁移，输出 from、to 与 backfilled 计数，随后退出，不执行其他操作。"
    )]
    Upgrade,
    /// 批量导入库外文件或目录到指定库内目录
    #[command(
        long_about = "批量导入库外文件或目录到指定库内目录\n\n源必须是数据目录外的本地路径；落在数据目录内时拒绝并提示改用 \
        register。目录复制为 <dest>/<源目录名>/ 并保留内部层级，单文件复制为 <dest>/<文件名>。目标已有同名路径时默认跳过，\
        --force 覆盖并原地刷新已有记录；内容与库内其它文档重复（checksum 命中）时始终跳过。导入只登记，不建索引；索引留给 \
        kc index 补建，--index 时同步建索引。\n\n--dest 接受相对数据目录的路径或 \
        inbox:/ 等别名，省略时默认 inbox；目标目录必须已存在。批量时每个源输出一行，失败写标准错误，末尾以 \
        added: count=<新增或覆盖的文档数> failed=<失败源数> 汇总，存在失败时退出码非零。"
    )]
    Add {
        /// 库外的文件或目录路径
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,
        /// 库内目标目录；省略时导入 inbox
        #[arg(long, value_name = "DIR")]
        dest: Option<PathBuf>,
        /// 覆盖已有同名文件并原地刷新记录
        #[arg(long, short = 'f')]
        force: bool,
        /// 导入后同步建索引；默认只登记，索引留给 kc index 补建
        #[arg(long)]
        index: bool,
    },
    /// 在库内新建目录
    #[command(
        long_about = "在库内新建目录\n\n只允许在受管位置（inbox、library、notes、captures、archived）内新建，父目录必须已存\
        在，数据目录与其一级根目录不可作为目标。\n\n每个目录输出 `created: path=<path> id=-`；批量时逐个输出，失败写标准错误，\
        末尾以 `created: count=<N> failed=<M>` 汇总，存在失败时退出码非零。\n\n`--date` 只接受一个父目录，\
        在它下面新建当天日期目录（YYYY-MM-DD）；同名已存在时依次尝试 ` (2)`、` (3)`，最多 100 次。"
    )]
    Mkdir {
        /// 要新建的目录路径；支持 inbox:/ 等别名
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,
        /// 在给定父目录下新建当天日期目录（YYYY-MM-DD），冲突时依次尝试 ` (2)` 起
        #[arg(long)]
        date: bool,
    },
    /// 在库内新建空文件并登记；已存在时幂等处理
    #[command(
        long_about = "在库内新建空文件并登记；已存在时幂等处理\n\n只允许在受管位置（inbox、library、notes、captures、archived）\
        内新建，父目录必须已存在。目标不存在时新建空文件并登记；目标已存在但未登记时补登记；已登记时跳过。\n\n新建输出 \
        `created: path=<path> id=<id>`，补登记输出 `registered: id=<id> path=<path>`，跳过输出 \
        `skipped: path=<path> reason=registered`；批量时逐个输出，失败写标准错误，末尾以 \
        `created: count=<新建与补登记数> failed=<M>` 汇总，存在失败时退出码非零。"
    )]
    Touch {
        /// 要新建或补登记的文件路径；支持 inbox:/ 等别名
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,
    },
    /// 就地登记已存在的库内文件，不复制、不移动
    #[command(
        long_about = "就地登记已存在的库内文件，不复制、不移动\n\n只登记受管位置（inbox、library、notes、captures、archived）内已存在的普通\
        文件；已登记的记录会刷新标题、校验和与索引，其余字段保持不变。可重复执行，可一次传入多个路\
        径，目录按可见文件递归展开（跳过隐藏项与符号链接）。\n\n单个普通文件输出 \
        `registered: id=<id> path=<path>`；批量时每个成功项输出同格式一行，失败项以 \
        `register failed: path=<path> error=<text>` 写入标准错误，末尾以 \
        `registered: count=<N> failed=<M>` 汇总，存在失败时退出码非零。"
    )]
    Register {
        /// 已存在的文件或目录路径，绝对路径或按当前工作目录解析
        paths: Vec<PathBuf>,
    },
    /// 在库内复制文件或目录，副本登记为独立文档
    #[command(
        long_about = "在库内复制文件或目录，副本登记为独立文档\n\n源与目标都必须位于受管位置内且不能是根目录，目标不能已存在，也不能位于源之内。\n\n输出 copied \
        的文件数与新登记文档数。"
    )]
    Cp {
        /// 源路径；支持 inbox:/ 等别名
        src: PathBuf,
        /// 目标路径；支持 inbox:/ 等别名
        dst: PathBuf,
    },
    /// 在库内移动或改名文件/目录
    #[command(
        long_about = "在库内移动或改名文件/目录\n\n目标不能已存在，同目录改名等价于移动。\n\n输出 moved 的文档数。"
    )]
    Mv {
        /// 源路径；支持 inbox:/ 等别名
        src: PathBuf,
        /// 目标路径；支持 inbox:/ 等别名
        dst: PathBuf,
    },
    /// 把库内条目移入回收站，或彻底删除
    #[command(
        long_about = "把库内条目移入回收站，或彻底删除\n\n回收站是数据目录下的 .trash，不走系统 GIO 回收站。单个条目输出 trashed 的\
        原路径与 uuid，多个条目输出 count。可一次传入多个路径，逐项尽力，失败写标准错误，末尾以 \
        `trashed: count=<成功条目数> failed=<失败条目数>` 汇总，存在失败时退出码非零。\n\n--permanent 跳过回收站，直接删除文件、\
        记录与索引条目，不可恢复，输出前缀改为 deleted。"
    )]
    Rm {
        /// 库内路径；支持 inbox:/ 等别名
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,
        /// 跳过回收站，彻底删除文件、记录与索引条目
        #[arg(long)]
        permanent: bool,
    },
    /// 回收站：列出、清空与恢复
    #[command(
        long_about = "回收站：列出、清空与恢复\n\n条目保存在数据目录下的 .trash，并记录原路径，恢复时写回原路径。"
    )]
    Trash {
        #[command(subcommand)]
        cmd: TrashCmd,
    },
    /// 将文档归入 library 下的分类目录
    #[command(
        long_about = "将文档归入 library 下的分类目录\n\n按文档 id 取路径，移动到 library/<category>/ 下并保持文件名不变，\
        lifecycle 置为 archived。\n\n输出 dispatched 的 id 与新路径。"
    )]
    Dispatch {
        /// 文档 id，取自 search 或 archive 的输出
        id: i64,
        /// library 下的分类目录名
        category: String,
    },
    /// 归档文件：--category 保留路径，--record 写入 UUID 存储
    #[command(
        long_about = "归档文件：--category 保留路径，--record 写入 UUID 存储\n\n未登记的文件先登记：位于 inbox 的按 inbox 登记，其\
        余按库内文件登记。\n\n--category 移动到 library/<category> 并保留数据目录内的相对路径；--record 移动到 \
        archived/<扩展名>/<uuid>.<扩展名>，两者必须给出一个。\n\n默认输出 uuid、原始文件名与内部路径，--uuid 只输出 \
        uuid 与内部路径。"
    )]
    Archive {
        /// 一个或多个待归档的本地路径
        paths: Vec<PathBuf>,
        /// 分类目录名，归档到 library/<category>
        #[arg(long, group = "mode")]
        category: Option<String>,
        /// 写入 UUID 存储，归档到 archived/<扩展名>/<uuid>
        #[arg(long, group = "mode")]
        record: bool,
        /// 只输出 UUID 与内部路径
        #[arg(long)]
        uuid: bool,
    },
    /// 抓取网页入库到 captures
    #[command(
        long_about = "抓取网页入库到 captures\n\n取给定 URL 的正文存入 captures 并登记，输出 captured 的 id 与标题。"
    )]
    Capture {
        /// 待抓取的网页地址
        url: String,
    },
    /// 生成或查看已登记文档的 AI 摘要
    #[command(
        long_about = "生成或查看已登记文档的 AI 摘要\n\n只接受知识库内已登记的本地文档；已有摘要直接输出，否则提取正文并请求 Hermes API Server。KNOWCRAFT_HERMES_API_KEY 提供鉴权密钥；地址和模型从 Knowcraft 配置的 [ai] 读取。正文不超过 128 KiB 时直送，超过则分段摘要并合并。--note 另把摘要写成 notes/ 下的 Markdown 笔记并登记。"
    )]
    Summary {
        /// 已登记的本地文档路径
        path: PathBuf,
        /// 同时把摘要导出为 notes/ 下的 Markdown 笔记
        #[arg(long)]
        note: bool,
    },
    /// 文档标签：移除
    #[command(long_about = "文档标签：移除\n\n详见 tags remove。")]
    Tags {
        #[command(subcommand)]
        cmd: TagsCmd,
    },
    /// PDF 注释：列出或从文件同步
    #[command(
        long_about = "PDF 注释：列出或从文件同步\n\nannotations list 输出单篇文档的注释，annotations sync 扫描全部 PDF 回写。"
    )]
    Annotations {
        #[command(subcommand)]
        cmd: AnnotationsCmd,
    },
    /// Hermes AI 原型配置
    #[command(long_about = "Hermes AI 原型配置；见 ai prepare。")]
    Ai {
        #[command(subcommand)]
        cmd: AiCmd,
    },
    /// 启动本地构建的 GUI
    #[command(long_about = "启动本地构建的 GUI；见 run gui。")]
    Run {
        #[command(subcommand)]
        cmd: RunCmd,
    },
    /// 安装桌面集成：desktop、portal、file-manager、noctalia 或 all
    #[command(
        long_about = "安装桌面集成与 noctalia 模板\n\n分量：desktop 安装 desktop 入口与图标；portal 安装文件选择器后端；\
        file-manager 将 Knowcraft 设为默认文件管理器，要求 desktop 已安装；noctalia 安装把 noctalia \
        调色板渲染成 Knowcraft 主题的用户模板。all 依 desktop、portal、file-manager、noctalia 顺序安装，\
        单步失败不阻断后续。\n\n服务文件需要 GUI 可执行文件，默认先找 kc 同目录的 \
        knowcraft，再在 PATH 中查找；可用 --executable 覆盖。"
    )]
    Install {
        /// 分量：desktop、portal、file-manager、noctalia 或 all
        component: String,
        /// GUI 可执行文件路径；省略时自动查找 knowcraft
        #[arg(long, value_name = "PATH")]
        executable: Option<PathBuf>,
    },
    /// 卸载桌面集成：desktop、portal、file-manager、noctalia 或 all
    #[command(
        long_about = "卸载桌面集成与 noctalia 模板\n\nall 依 noctalia、file-manager、portal、desktop 顺序卸载。卸载 file-manager 时恢复\
        之前的默认处理程序；卸载 desktop 时恢复或删除安装前的文件；卸载 noctalia 时摘掉模板注册条目，\
        模板文件在安装后被改过则保留。"
    )]
    Uninstall {
        /// 分量：desktop、portal、file-manager、noctalia 或 all
        component: String,
    },
    /// 触发桌面集成 D-Bus 服务的按需激活
    #[command(long_about = "触发桌面集成 D-Bus 服务的按需激活\n\n见 activate dbus。")]
    Activate {
        #[command(subcommand)]
        cmd: ActivateCmd,
    },
    /// 文档查看服务：运行 edoc-tools 协议 server，或列出支持的文档类型
    #[command(
        long_about = "文档查看服务：edoc-tools 的 epdfinfo 协议后端，协议兼容。\n\n\
        `run` 从 stdin 逐行读协议命令（open/renderpage/search 等），响应写 stdout，quit 或 EOF \
        后退出；可选 ERROR-LOGFILE 参数把 stderr 追写到该文件（默认 /dev/null）。为兼容 edoc-tools \
        的既有调用，省略子命令时等同 `run`，位置参数照旧当作 ERROR-LOGFILE。\n\n \
        `list` 列出服务能打开的文档类型：每行 `扩展名<TAB>后端`。后端为 pdf（pdfcraft）、\
        word（WordCraft）、slides（DeckCraft）。实际按文件内容而非扩展名选择后端，xml 仅在 \
        Flat OPC / WordML 2003 时归 word。\n\n \
        本组命令是纯文档服务，不初始化知识库、不获取写锁，可与其他 kc 命令并行。"
    )]
    DocServer {
        #[command(subcommand)]
        cmd: Option<DocServerCmd>,
        /// 运行时的 stderr 追写目标；省略时丢弃（仅对 run 有效）
        #[arg(value_name = "ERROR-LOGFILE")]
        error_log: Option<String>,
    },
    /// 外部 send-to 插件：列出可用插件或发送文件
    #[command(
        long_about = "外部 send-to 插件：列出可用插件或发送文件\n\n插件由外部注册；发送时自动选择唯一的发送动作。\n\n该组命令只读插件清单与发送文件，不打开数\
        据库。"
    )]
    Sendto {
        #[command(subcommand)]
        cmd: SendtoCmd,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Cmd::Init { shell } = &cli.cmd {
        let mut cmd = Cli::command();
        generate(Shell::from(*shell), &mut cmd, "kc", &mut std::io::stdout());
        return Ok(());
    }
    if let Cmd::DocServer { cmd, error_log } = &cli.cmd {
        // 纯文档服务：不加载配置、不开 store、不碰写锁，须在 Config::load 之前返回。
        return match cmd {
            Some(DocServerCmd::Run { error_log }) => run_doc_server(error_log.as_deref()),
            Some(DocServerCmd::List { json, jsonl }) => run_doc_server_list(*json, *jsonl),
            // 省略子命令时等同 run，兼容 edoc-tools 的 `kc doc-server [LOGFILE]`。
            None => run_doc_server(error_log.as_deref()),
        };
    }
    if let Cmd::Search { limit, .. } = &cli.cmd {
        if *limit < -1 {
            anyhow::bail!("--limit must be 0, -1, or a positive number");
        }
        if *limit > MAX_LIMIT {
            anyhow::bail!("--limit must be at most {MAX_LIMIT}");
        }
    }
    if let Cmd::Similar { limit, .. } = &cli.cmd {
        if *limit < 1 {
            anyhow::bail!("--limit must be a positive number");
        }
        if *limit > MAX_LIMIT {
            anyhow::bail!("--limit must be at most {MAX_LIMIT}");
        }
    }
    if let Cmd::Sendto { cmd } = &cli.cmd {
        return run_sendto_group(cmd);
    }
    if let Cmd::Activate { cmd } = &cli.cmd {
        return run_activate_group(cmd);
    }
    if let Cmd::Ai { cmd } = &cli.cmd {
        return run_ai_group(cmd);
    }
    if let Cmd::Run { cmd } = &cli.cmd {
        return run_run_group(cmd);
    }
    match &cli.cmd {
        Cmd::Install {
            component,
            executable,
        } => return run_desktop_install(component, executable.as_deref()),
        Cmd::Uninstall { component } => return run_desktop_uninstall(component),
        Cmd::Status {
            component: Some(component),
            json,
        } => return run_desktop_status(component, *json),
        _ => {}
    }
    let cfg = knowcraft_core::config::Config::load()?;
    if matches!(&cli.cmd, Cmd::Upgrade) {
        let (_, report) = knowcraft_core::store::Store::open_with_report(&cfg.data_dir)?;
        println!(
            "upgrade: from={} to={} backfilled={}",
            report.from, report.to, report.backfilled
        );
        return Ok(());
    }
    let store = knowcraft_core::store::Store::open(&cfg.data_dir)?;
    let wf = Workflow::new(store.clone(), cfg.data_dir.clone())?;
    match cli.cmd {
        // Init、Upgrade 与 Sendto 等在上面已提前返回。
        Cmd::Init { .. } => {}
        Cmd::DocServer { .. } => {}
        Cmd::Upgrade => {}
        Cmd::Sendto { .. } => {}
        Cmd::Activate { .. } => {}
        Cmd::Ai { .. } | Cmd::Run { .. } => {}
        Cmd::Install { .. }
        | Cmd::Uninstall { .. }
        | Cmd::Status {
            component: Some(_), ..
        } => {}
        Cmd::Search {
            query,
            json,
            jsonl,
            limit,
        } => {
            let index = Index::open(&cfg.data_dir)?;
            let limit = if limit == 0 || limit == -1 {
                store.count_documents()?
            } else {
                limit as usize
            };
            let hits = knowcraft_core::search::search(&store, &index, &query, limit)?;
            // JSON 与 JSONL 模式把空库视为“没有命中”；文本模式保留原有报错。
            if !json && !jsonl && hits.is_empty() && indexed_documents(&store)?.is_empty() {
                anyhow::bail!("no documents indexed yet; add files first");
            }
            let ids: Vec<i64> = hits.iter().map(|hit| hit.document_id).collect();
            let mut tags = Tags::new(store.clone()).list_for_many(&ids)?;
            let hits: Vec<SearchHit> = hits
                .into_iter()
                .map(|hit| SearchHit {
                    id: hit.document_id,
                    path: hit.path,
                    title: hit.title,
                    snippet: hit.snippet,
                    tags: tags.remove(&hit.document_id).unwrap_or_default(),
                    types: hit
                        .types
                        .into_iter()
                        .map(|source| source_name(source).to_owned())
                        .collect(),
                })
                .collect();
            if json {
                let mut output = serde_json::to_vec(&hits)?;
                output.push(b'\n');
                std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
            } else if jsonl {
                let mut output = Vec::new();
                for hit in &hits {
                    output.extend_from_slice(&serde_json::to_vec(hit)?);
                    output.push(b'\n');
                }
                std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
            } else {
                for hit in &hits {
                    println!("{} {}", hit.id, hit.path);
                }
            }
        }
        Cmd::Similar {
            path,
            limit,
            json,
            jsonl,
        } => {
            let index = Index::open(&cfg.data_dir)?;
            let hits: Vec<SimilarHit> = knowcraft_core::recommend::similar_documents(
                &index,
                &cfg.data_dir,
                &path,
                knowcraft_core::recommend::Scope::All,
                limit as usize,
            )?
            .into_iter()
            .map(|hit| SimilarHit {
                path: hit.path,
                title: hit.title,
                score: hit.score,
            })
            .collect();
            if json {
                let mut output = serde_json::to_vec(&hits)?;
                output.push(b'\n');
                std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
            } else if jsonl {
                let mut output = Vec::new();
                for hit in &hits {
                    output.extend_from_slice(&serde_json::to_vec(hit)?);
                    output.push(b'\n');
                }
                std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
            } else {
                for hit in &hits {
                    println!("{}: {}", hit.path, hit.title);
                }
            }
        }
        Cmd::Ls { dir, json, jsonl } => {
            let cwd = std::env::current_dir()?;
            let input = dir.unwrap_or_else(|| PathBuf::from("."));
            let output = match resolve(&cfg.data_dir, &input) {
                Resolved::Trash => render_trash_ls(&store, &cfg.data_dir, json, jsonl)?,
                Resolved::Path(directory) => {
                    let directory = absolute(directory)?;
                    let entries = knowcraft_core::listing::list_directory(&store, &directory)?;
                    render_ls(&entries, &cwd, json, jsonl)?
                }
            };
            std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
        }
        Cmd::Index {
            reindex,
            path,
            threads,
            verbose,
        } => {
            let request = if reindex {
                IndexRequest::Rebuild
            } else {
                let scope = match path {
                    Some(path) => {
                        let path = match resolve(&cfg.data_dir, &path) {
                            Resolved::Path(path) => absolute(path)?,
                            Resolved::Trash => anyhow::bail!("the trash is not an index target"),
                        };
                        if !path.starts_with(&cfg.data_dir) {
                            anyhow::bail!(
                                "index path must be inside {}: {}",
                                cfg.data_dir.display(),
                                path.display()
                            );
                        }
                        IndexScope::Paths(vec![path])
                    }
                    None => IndexScope::All,
                };
                IndexRequest::Incremental { scope }
            };
            let lock = Arc::new(WriteLock::new(&cfg.data_dir));
            let maintenance = IndexMaintenance::new(
                store.clone(),
                Index::open(&cfg.data_dir)?,
                cfg.data_dir.clone(),
                lock,
            );
            let maintenance = match threads {
                Some(threads) => maintenance.with_threads(threads.get()),
                None => maintenance,
            };
            let report = if verbose {
                maintenance.run_with_progress(request, |event| match event {
                    IndexEvent::Finished { path, ok } => {
                        println!(
                            "indexing {} ... {}",
                            path.display(),
                            if ok { "done" } else { "failed" }
                        );
                    }
                    IndexEvent::Begin { .. } | IndexEvent::Done(_) => {}
                })?
            } else {
                maintenance.run(request)?
            };
            println!(
                "indexed: {} unchanged: {} skipped_unregistered: {} missing: {} failed: {} orphans_removed: {}",
                report.indexed, report.unchanged, report.skipped_unregistered, report.missing,
                report.failed, report.orphans_removed
            );
        }
        Cmd::Add {
            paths,
            dest,
            force,
            index,
        } => {
            let ops = file_ops(&store, &cfg.data_dir)?;
            let sources = paths
                .into_iter()
                .map(absolute)
                .collect::<anyhow::Result<Vec<_>>>()?;
            let dest = resolve_dest(&cfg.data_dir, dest.as_deref())?;
            let single = sources.len() == 1 && !sources[0].is_dir();
            if !index {
                eprintln!("hint: index not built; run 'kc index' to build it later");
            }
            let report = ops.import_all(&sources, &dest, force, index)?;
            if single {
                if let Some(failure) = report.failed.first() {
                    anyhow::bail!("{}", failure.error);
                }
                match report.entries.first().map(|entry| &entry.outcome) {
                    Some(Imported::File(doc)) => {
                        println!("added: id={} path={}", doc.id, doc.path);
                    }
                    Some(Imported::Updated(doc)) => {
                        println!("updated: id={} path={}", doc.id, doc.path);
                    }
                    Some(Imported::SkippedExisting) => {
                        println!("skipped: path={} reason=existing", sources[0].display());
                    }
                    Some(Imported::SkippedDuplicate) => {
                        println!("skipped: path={} reason=duplicate", sources[0].display());
                    }
                    _ => anyhow::bail!("no document imported"),
                }
                return Ok(());
            }
            let mut added = 0;
            for entry in &report.entries {
                match &entry.outcome {
                    Imported::File(doc) => {
                        added += 1;
                        println!("added: id={} path={}", doc.id, doc.path);
                    }
                    Imported::Updated(doc) => {
                        added += 1;
                        println!("updated: id={} path={}", doc.id, doc.path);
                    }
                    Imported::Directory(report) => {
                        added += report.imported + report.updated;
                        println!(
                            concat!(
                                "imported: path={} imported={} updated={}",
                                " skipped_existing={} skipped_duplicate={}"
                            ),
                            entry.source.display(),
                            report.imported,
                            report.updated,
                            report.skipped_existing,
                            report.skipped_duplicate
                        );
                    }
                    Imported::SkippedExisting => {
                        println!("skipped: path={} reason=existing", entry.source.display());
                    }
                    Imported::SkippedDuplicate => {
                        println!("skipped: path={} reason=duplicate", entry.source.display());
                    }
                }
            }
            for failure in &report.failed {
                eprintln!(
                    "add failed: path={} error={}",
                    failure.source.display(),
                    failure.error
                );
            }
            println!("added: count={} failed={}", added, report.failed.len());
            if !report.failed.is_empty() {
                anyhow::bail!("{} path(s) failed to add", report.failed.len());
            }
        }
        Cmd::Mkdir { paths, date } => {
            let ops = file_ops(&store, &cfg.data_dir)?;
            let paths = paths
                .into_iter()
                .map(absolute)
                .collect::<anyhow::Result<Vec<_>>>()?;
            if date {
                let [parent] = paths.as_slice() else {
                    anyhow::bail!("--date takes exactly one parent directory");
                };
                let path = create_dated_folder(&ops, parent)?;
                println!("created: path={} id=-", path.display());
                return Ok(());
            }
            if let [path] = paths.as_slice() {
                ops.create(path, true)?;
                println!("created: path={} id=-", path.display());
                return Ok(());
            }
            let mut created = 0;
            for path in &paths {
                match ops.create(path, true) {
                    Ok(_) => {
                        created += 1;
                        println!("created: path={} id=-", path.display());
                    }
                    Err(error) => {
                        eprintln!("mkdir failed: path={} error={error}", path.display());
                    }
                }
            }
            let failed = paths.len() - created;
            println!("created: count={created} failed={failed}");
            if failed > 0 {
                anyhow::bail!("{failed} path(s) failed to create");
            }
        }
        Cmd::Touch { paths } => {
            let ops = file_ops(&store, &cfg.data_dir)?;
            let paths = paths
                .into_iter()
                .map(absolute)
                .collect::<anyhow::Result<Vec<_>>>()?;
            if let [path] = paths.as_slice() {
                match ops.touch(path)? {
                    Touched::Created(doc) => {
                        println!("created: path={} id={}", doc.path, doc.id);
                    }
                    Touched::Registered(doc) => {
                        println!("registered: id={} path={}", doc.id, doc.path);
                    }
                    Touched::Skipped => {
                        println!("skipped: path={} reason=registered", path.display());
                    }
                }
                return Ok(());
            }
            let mut created = 0;
            for path in &paths {
                match ops.touch(path) {
                    Ok(Touched::Created(doc)) => {
                        created += 1;
                        println!("created: path={} id={}", doc.path, doc.id);
                    }
                    Ok(Touched::Registered(doc)) => {
                        created += 1;
                        println!("registered: id={} path={}", doc.id, doc.path);
                    }
                    Ok(Touched::Skipped) => {
                        println!("skipped: path={} reason=registered", path.display());
                    }
                    Err(error) => {
                        eprintln!("touch failed: path={} error={error}", path.display());
                    }
                }
            }
            let failed = paths.len() - created;
            println!("created: count={created} failed={failed}");
            if failed > 0 {
                anyhow::bail!("{failed} path(s) failed to create");
            }
        }
        Cmd::Register { paths } => {
            let ops = file_ops(&store, &cfg.data_dir)?;
            let paths = paths
                .into_iter()
                .map(absolute)
                .collect::<anyhow::Result<Vec<_>>>()?;
            let single = paths.len() == 1 && !paths[0].is_dir();
            let report = ops.register_all(&paths)?;
            if single {
                let [doc] = report.registered.as_slice() else {
                    let reason = report
                        .failed
                        .first()
                        .map_or("no document registered", |failure| failure.error.as_str());
                    anyhow::bail!("{reason}");
                };
                println!("registered: id={} path={}", doc.id, doc.path);
                return Ok(());
            }
            for doc in &report.registered {
                println!("registered: id={} path={}", doc.id, doc.path);
            }
            for failure in &report.failed {
                eprintln!(
                    "register failed: path={} error={}",
                    failure.path.display(),
                    failure.error
                );
            }
            println!(
                "registered: count={} failed={}",
                report.registered.len(),
                report.failed.len()
            );
            if !report.failed.is_empty() {
                anyhow::bail!("{} path(s) failed to register", report.failed.len());
            }
        }
        Cmd::Cp { src, dst } => {
            let ops = file_ops(&store, &cfg.data_dir)?;
            let report = ops.copy(&absolute(src)?, &absolute(dst)?)?;
            println!(
                "copied: files={} registered={}",
                report.files, report.registered
            );
        }
        Cmd::Mv { src, dst } => {
            let ops = file_ops(&store, &cfg.data_dir)?;
            let report = ops.move_path(&absolute(src)?, &absolute(dst)?)?;
            println!("moved: docs={}", report.docs);
        }
        Cmd::Rm { paths, permanent } => {
            let ops = file_ops(&store, &cfg.data_dir)?;
            let single = paths.len() == 1;
            let mut targets = Vec::new();
            let mut alias_failures = Vec::new();
            for path in paths {
                match resolve(&cfg.data_dir, &path) {
                    Resolved::Path(path) => targets.push(absolute(path)?),
                    Resolved::Trash => {
                        alias_failures.push((path, "the trash is not a delete target".to_string()));
                    }
                }
            }
            let report = ops.delete_all(&targets, permanent)?;
            let print_removed = |entry: &DeleteEntry| match &entry.outcome {
                DeleteOutcome::Trashed(report) => {
                    if let [uuid] = report.uuids.as_slice() {
                        println!("trashed: path={} uuid={uuid}", entry.path.display());
                    } else {
                        println!(
                            "trashed: path={} count={}",
                            entry.path.display(),
                            report.trashed
                        );
                    }
                }
                DeleteOutcome::Purged(report) => {
                    println!(
                        "deleted: path={} count={}",
                        entry.path.display(),
                        report.deleted
                    );
                }
            };
            if single {
                if let Some((path, error)) = alias_failures.first() {
                    anyhow::bail!("{error}: {}", path.display());
                }
                match (report.removed.first(), report.failed.first()) {
                    (Some(entry), _) => {
                        print_removed(entry);
                        return Ok(());
                    }
                    (None, Some(failure)) => anyhow::bail!("{}", failure.error),
                    (None, None) => anyhow::bail!("no path removed"),
                }
            }
            for entry in &report.removed {
                print_removed(entry);
            }
            for failure in &report.failed {
                eprintln!(
                    "rm failed: path={} error={}",
                    failure.path.display(),
                    failure.error
                );
            }
            for (path, error) in &alias_failures {
                eprintln!("rm failed: path={} error={}", path.display(), error);
            }
            let failed = report.failed.len() + alias_failures.len();
            if permanent {
                println!("deleted: count={} failed={}", report.removed.len(), failed);
            } else {
                println!("trashed: count={} failed={}", report.removed.len(), failed);
            }
            if failed > 0 {
                anyhow::bail!("{failed} path(s) failed to remove");
            }
        }
        Cmd::Trash { cmd } => match cmd {
            TrashCmd::List { json, jsonl } => {
                let output = render_trash_ls(&store, &cfg.data_dir, json, jsonl)?;
                std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
            }
            TrashCmd::Empty { yes, json } => {
                if !confirm_empty_trash(yes)? {
                    println!("cancelled: nothing removed");
                    return Ok(());
                }
                let ops = file_ops(&store, &cfg.data_dir)?;
                let report = ops.empty_trash()?;
                if json {
                    let payload = serde_json::json!({
                        "documents": report.documents,
                        "files": report.files,
                    });
                    let mut output = serde_json::to_vec(&payload)?;
                    output.push(b'\n');
                    std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
                } else {
                    println!(
                        "emptied: documents={} files={}",
                        report.documents, report.files
                    );
                }
            }
            TrashCmd::Restore { uuid } => {
                let ops = file_ops(&store, &cfg.data_dir)?;
                let doc = ops.restore(&uuid)?;
                println!("restored: path={}", doc.path);
            }
        },
        Cmd::Dispatch { id, category } => {
            let doc = wf.dispatch(id, &category)?;
            println!("dispatched: id={} path={}", doc.id, doc.path);
        }
        Cmd::Capture { url } => {
            let cap = knowcraft_core::capture::Capture::new(store, cfg.data_dir)?;
            let doc = cap.fetch(&url)?;
            println!("captured: id={} title={}", doc.id, doc.title);
        }
        Cmd::Status {
            component: None,
            json,
        } => {
            let inbox = wf.list_inbox()?;
            let docs = indexed_documents(&store)?;
            if json {
                let payload = serde_json::json!({
                    "data_dir": cfg.data_dir.display().to_string(),
                    "indexed": docs.len(),
                    "inbox": inbox.len(),
                });
                let mut output = serde_json::to_vec(&payload)?;
                output.push(b'\n');
                std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
            } else {
                println!("data_dir: {}", cfg.data_dir.display());
                println!("indexed: {}", docs.len());
                println!("inbox: {}", inbox.len());
            }
        }
        Cmd::Cleanup => {
            use std::io::{IsTerminal, Write};
            let tty = std::io::stdout().is_terminal();
            let index = Index::open(&cfg.data_dir)?;
            let exclusions = knowcraft_core::exclusions::IndexExclusions::current(&cfg.data_dir);
            let report = knowcraft_core::cleanup::cleanup_documents(
                &store,
                &index,
                &exclusions,
                |p| {
                    // fzf 风格：同一行用回车符重绘，不逐条换行刷屏；非终端不输出。
                    if tty {
                        let pct = p.scanned as f64 * 100.0 / p.total as f64;
                        print!(
                            "\rcleaning {}/{} removed={} ({:.1}%)",
                            p.scanned, p.total, p.removed, pct
                        );
                        let _ = std::io::stdout().flush();
                    }
                },
            )?;
            if tty {
                println!();
            }
            println!(
                "cleanup: scanned={} removed={} index_removed={} reindexed={}",
                report.scanned, report.removed, report.index_removed, report.reindexed
            );
        }
        Cmd::Annotations { cmd } => {
            let lock = Arc::new(WriteLock::new(&cfg.data_dir));
            let annotations = PdfAnnotations::new(store.clone(), cfg.data_dir.clone(), lock);
            match cmd {
                AnnotationsCmd::List { id } => {
                    for annotation in annotations.list(id)? {
                        println!(
                            "{} {} {} {}",
                            annotation.nm,
                            annotation.page,
                            annotation.kind,
                            annotation.note_text.unwrap_or_default()
                        );
                    }
                }
                AnnotationsCmd::Sync => {
                    let mut synced = 0;
                    for doc in store.list_documents()? {
                        if doc.doc_type == "pdf" {
                            synced += annotations.sync_from_pdf(doc.id)?;
                        }
                    }
                    println!("synced: {synced}");
                }
            }
        }
        Cmd::Summary { path, note } => {
            let summarizer = knowcraft_core::ai::Summarizer::new(
                store.clone(),
                cfg.data_dir.clone(),
                Arc::new(WriteLock::new(&cfg.data_dir)),
                cfg.ai.clone(),
            );
            let summary = summarizer.summarize(&path)?;
            println!("{summary}");
            if note {
                let saved = summarizer.export_note(&path, &summary)?;
                println!("note: {}", saved.path);
            }
        }
        Cmd::Tags { cmd } => match cmd {
            TagsCmd::Remove { id, tag } => {
                let removed = Tags::new(store.clone()).remove(id, &tag)?;
                println!("removed: {removed}");
            }
        },
        Cmd::Archive {
            paths,
            category,
            record,
            uuid,
        } => {
            let index = Index::open(&cfg.data_dir)?;
            let archive = knowcraft_core::archive::Archive::new(cfg.data_dir.clone())?;
            for path in paths {
                let path_text = path.to_string_lossy();
                let doc = match store.find_by_path(&path_text)? {
                    Some(doc) => doc,
                    None => {
                        let inbox = path.starts_with(cfg.data_dir.join("inbox"));
                        if inbox {
                            wf.register_inbox_file(&path)?
                        } else {
                            wf.register_library_file(&path)?
                        }
                    }
                };
                let archived = if let Some(category) = category.as_deref() {
                    archive.archive_to_library(&store, &index, doc.id, category)?
                } else if record {
                    archive.archive_record(&store, &index, doc.id)?
                } else {
                    anyhow::bail!("archive requires --category or --record");
                };
                if uuid {
                    println!("{} {}", archived.uuid, archived.path);
                } else {
                    println!(
                        "{} {} {}",
                        archived.uuid, archived.original_name, archived.path
                    );
                }
            }
        }
    }
    Ok(())
}

/// 文档查看服务主循环：逐行读协议命令，响应写 stdout。
///
/// 行为与 pdf-tools 的 epdfinfo 一致：`quit` 或 stdin EOF 后退出码 0，
/// 读错误退出码 2；命令出错返回 ERR 记录并继续。
/// `kc doc-server list`：打印 core 里声明的可预览文档类型。
fn run_doc_server_list(json: bool, jsonl: bool) -> anyhow::Result<()> {
    let output = render_format_list(json, jsonl)?;
    std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
    Ok(())
}

fn render_format_list(json: bool, jsonl: bool) -> anyhow::Result<Vec<u8>> {
    let rows: Vec<(&str, &str)> = knowcraft_core::viewer::formats::supported_extensions().collect();
    if json {
        let payload: Vec<_> = rows
            .iter()
            .map(|(extension, backend)| {
                serde_json::json!({"extension": extension, "backend": backend})
            })
            .collect();
        let mut output = serde_json::to_vec(&payload)?;
        output.push(b'\n');
        return Ok(output);
    }
    if jsonl {
        let mut output = Vec::new();
        for (extension, backend) in rows {
            serde_json::to_writer(
                &mut output,
                &serde_json::json!({"extension": extension, "backend": backend}),
            )?;
            output.push(b'\n');
        }
        return Ok(output);
    }
    let mut output = String::new();
    for (extension, backend) in rows {
        output.push_str(extension);
        output.push('\t');
        output.push_str(backend);
        output.push('\n');
    }
    Ok(output.into_bytes())
}

fn run_doc_server(error_log: Option<&str>) -> anyhow::Result<()> {
    use std::io::{BufRead, Write};

    use knowcraft_core::viewer::commands::Flow;
    use knowcraft_core::viewer::protocol::encode::Response;
    use knowcraft_core::viewer::protocol::ParsedLine;

    if !redirect_stderr(error_log.unwrap_or("/dev/null")) {
        eprintln!("kc doc-server: Unable to redirect stderr");
        std::process::exit(2);
    }

    let mut session = knowcraft_core::viewer::Session::new();
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut writer = stdout.lock();

    loop {
        let mut line: Vec<u8> = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(n) => {
                if n <= 1 || line.last() != Some(&b'\n') {
                    eprintln!(
                        "Skipped parts of a line: `{}'",
                        String::from_utf8_lossy(&line)
                    );
                    continue;
                }
                line.pop();
                let text = String::from_utf8_lossy(&line).into_owned();
                let Some(parsed) = ParsedLine::parse(&text) else {
                    continue;
                };
                match knowcraft_core::viewer::commands::run(
                    &mut session,
                    &parsed.name,
                    &parsed.args,
                ) {
                    Ok((response, flow)) => {
                        let _ = writer.write_all(&response.buf);
                        let _ = writer.flush();
                        if matches!(flow, Flow::Quit) {
                            std::process::exit(0);
                        }
                    }
                    Err(message) => {
                        let mut response = Response::new();
                        response.err(&message);
                        let _ = writer.write_all(&response.buf);
                        let _ = writer.flush();
                    }
                }
            }
            Err(_) => std::process::exit(2),
        }
    }
    Ok(())
}

/// 把 stderr 重定向到 `path`（O_APPEND 追写），与 epdfinfo 行为一致。
fn redirect_stderr(path: &str) -> bool {
    use std::ffi::CString;
    let Ok(c) = CString::new(path) else {
        return false;
    };
    // SAFETY: `c` 是有效的 NUL 结尾路径。
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT,
            0o666,
        )
    };
    if fd < 0 {
        return false;
    }
    // SAFETY: 两个描述符都有效；复制替换 stderr。
    let ok = unsafe { libc::dup2(fd, libc::STDERR_FILENO) } >= 0;
    // SAFETY: `fd` 是上面刚打开的，复制后不再需要。
    unsafe { libc::close(fd) };
    ok
}

/// 收集需要索引进 tantivy 的文档：inbox（pending）与 library（archived）。
fn indexed_documents(
    store: &knowcraft_core::store::Store,
) -> knowcraft_core::error::Result<Vec<knowcraft_core::model::Document>> {
    let mut docs = store.list_by_lifecycle("pending")?;
    docs.extend(store.list_by_lifecycle("archived")?);
    Ok(docs)
}

/// 清空回收站的确认：`--yes` 直接放行；TTY 下询问 y/N；
/// 非 TTY 且未传 `--yes` 时拒绝执行，避免脚本误删。
fn confirm_empty_trash(yes: bool) -> anyhow::Result<bool> {
    use std::io::{IsTerminal, Write};
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("refusing to empty the trash without --yes");
    }
    print!("Empty the trash? This cannot be undone. [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_lowercase().as_str(),
        "y" | "yes" | "1"
    ))
}

/// 把相对路径按当前工作目录换算为绝对路径；绝对路径原样返回。
fn absolute(path: PathBuf) -> anyhow::Result<PathBuf> {
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

/// 解析 `--dest`：别名前缀按数据目录展开，相对路径按数据目录拼接，
/// 绝对路径原样保留交由 core 校验；省略时使用 inbox。
fn resolve_dest(
    data_dir: &std::path::Path,
    dest: Option<&std::path::Path>,
) -> anyhow::Result<PathBuf> {
    let Some(dest) = dest else {
        return Ok(data_dir.join("inbox"));
    };
    match resolve(data_dir, dest) {
        Resolved::Trash => anyhow::bail!("--dest cannot be the trash"),
        Resolved::Path(path) if path.is_absolute() => Ok(path),
        Resolved::Path(path) => Ok(data_dir.join(path)),
    }
}

/// 构造绑定到 `data_dir` 的 `FileOps`：索引、写锁与存储均由调用方共享。
fn file_ops(store: &Store, data_dir: &std::path::Path) -> anyhow::Result<FileOps> {
    let index = Index::open(data_dir)?;
    let lock = Arc::new(WriteLock::new(data_dir));
    FileOps::new(store.clone(), index, data_dir.to_path_buf(), lock).map_err(Into::into)
}

/// 在 `parent` 下建当天日期目录，冲突时按 core 的候选序列递增。
fn create_dated_folder(
    ops: &FileOps,
    parent: &std::path::Path,
) -> anyhow::Result<std::path::PathBuf> {
    let day = knowcraft_core::util::date_folder_name()?;
    for attempt in 0..knowcraft_core::util::DATE_FOLDER_ATTEMPTS {
        let candidate = parent.join(knowcraft_core::util::date_folder_candidate(&day, attempt));
        match ops.create(&candidate, true) {
            Ok(_) => return Ok(candidate),
            Err(knowcraft_core::error::Error::FileOps(message))
                if message.starts_with("target already exists") => {}
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!(
        "no free date folder name under {} after {} attempts",
        parent.display(),
        knowcraft_core::util::DATE_FOLDER_ATTEMPTS
    )
}

/// 列出已注册 provider；文本模式每行 `id<TAB>name`。
fn render_provider_list(
    providers: &[knowcraft_core::sendto::ProviderSummary],
    json: bool,
) -> anyhow::Result<Vec<u8>> {
    if json {
        let payload: Vec<_> = providers
            .iter()
            .map(|provider| serde_json::json!({"id": provider.id, "name": provider.name}))
            .collect();
        let mut output = serde_json::to_vec(&payload)?;
        output.push(b'\n');
        return Ok(output);
    }
    let mut output = String::new();
    for provider in providers {
        output.push_str(&provider.id);
        output.push('\t');
        output.push_str(&provider.name);
        output.push('\n');
    }
    Ok(output.into_bytes())
}

fn write_provider_list(json: bool) -> anyhow::Result<()> {
    let providers = knowcraft_core::sendto::SendTo::discover().providers();
    let output = render_provider_list(&providers, json)?;
    std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
    Ok(())
}

fn run_sendto_group(cmd: &SendtoCmd) -> anyhow::Result<()> {
    match cmd {
        SendtoCmd::List { json } => write_provider_list(*json),
        SendtoCmd::Send { plugin, paths } => run_sendto(plugin, paths),
    }
}

fn run_sendto(plugin: &str, paths: &[PathBuf]) -> anyhow::Result<()> {
    let paths = paths
        .iter()
        .map(|path| absolute(path.clone()))
        .collect::<anyhow::Result<Vec<_>>>()?;
    for path in &paths {
        if !path.exists() {
            anyhow::bail!("path not found: {}", path.display());
        }
    }
    let outcome = knowcraft_core::sendto::SendTo::discover().send(plugin, &paths)?;
    println!(
        "sent: provider={} action={} accepted={} total={}",
        outcome.provider, outcome.action, outcome.accepted, outcome.total
    );
    Ok(())
}

/// `ls` 的 JSON 行；目录不写 `registered`。
#[derive(serde::Serialize)]
struct LsEntry {
    path: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    registered: Option<bool>,
}

/// `ls trash:/` 的 JSON 行。
#[derive(serde::Serialize)]
struct TrashLsEntry {
    uuid: String,
    path: String,
    title: String,
}

/// 列出回收站条目：以 `.trashinfo` 的原路径为准，缺失时回退到回收站路径。
fn render_trash_ls(
    store: &Store,
    data_dir: &std::path::Path,
    json: bool,
    jsonl: bool,
) -> anyhow::Result<Vec<u8>> {
    let trash = knowcraft_core::trash::Trash::new(data_dir.to_path_buf());
    let rows: Vec<TrashLsEntry> = store
        .list_by_lifecycle("trashed")?
        .into_iter()
        .map(|doc| {
            let original = trash
                .original_path(std::path::Path::new(&doc.path))
                .unwrap_or_else(|| PathBuf::from(&doc.path));
            TrashLsEntry {
                uuid: doc.uuid,
                path: original.to_string_lossy().into_owned(),
                title: doc.title,
            }
        })
        .collect();
    if json {
        let mut output = serde_json::to_vec(&rows)?;
        output.push(b'\n');
        return Ok(output);
    }
    if jsonl {
        let mut output = Vec::new();
        for row in &rows {
            output.extend_from_slice(&serde_json::to_vec(row)?);
            output.push(b'\n');
        }
        return Ok(output);
    }
    let mut output = String::new();
    for row in &rows {
        output.push_str(&row.uuid);
        output.push(' ');
        output.push_str(&row.path);
        output.push('\n');
    }
    Ok(output.into_bytes())
}

fn render_ls(
    entries: &[knowcraft_core::listing::DirectoryEntry],
    cwd: &std::path::Path,
    json: bool,
    jsonl: bool,
) -> anyhow::Result<Vec<u8>> {
    let rows: Vec<LsEntry> = entries
        .iter()
        .map(|entry| LsEntry {
            path: relative_path(&entry.path, cwd),
            title: entry.title.clone(),
            registered: entry.registered,
        })
        .collect();
    if json {
        let mut output = serde_json::to_vec(&rows)?;
        output.push(b'\n');
        return Ok(output);
    }
    if jsonl {
        let mut output = Vec::new();
        for row in &rows {
            output.extend_from_slice(&serde_json::to_vec(row)?);
            output.push(b'\n');
        }
        return Ok(output);
    }
    let mut output = String::new();
    for row in &rows {
        output.push_str(&row.path);
        output.push_str(": ");
        output.push_str(&row.title);
        if row.registered == Some(false) {
            output.push_str(" [unregistered]");
        }
        output.push('\n');
    }
    Ok(output.into_bytes())
}

/// 相对 shell CWD 的路径；不在 CWD 下时保留绝对路径。
fn relative_path(path: &std::path::Path, cwd: &std::path::Path) -> String {
    path.strip_prefix(cwd)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn run_ai_group(cmd: &AiCmd) -> anyhow::Result<()> {
    match cmd {
        AiCmd::Prepare => {
            let env_path = knowcraft_core::ai_setup::hermes_env_path()?;
            let config = knowcraft_core::config::Config::load()?;
            knowcraft_core::ai_setup::prepare(&env_path, &config.ai.api_base)?;
            println!("Hermes API Server ready");
        }
    }
    Ok(())
}

fn run_run_group(cmd: &RunCmd) -> anyhow::Result<()> {
    match cmd {
        RunCmd::Gui { ai } => {
            if *ai {
                let env_path = knowcraft_core::ai_setup::hermes_env_path()?;
                knowcraft_core::ai_setup::launch_gui(&std::env::current_exe()?, &env_path)?;
            } else {
                knowcraft_core::ai_setup::launch_gui_plain(&std::env::current_exe()?)?;
            }
        }
    }
    Ok(())
}

fn run_desktop_install(component: &str, executable: Option<&Path>) -> anyhow::Result<()> {
    let executable = resolve_gui_executable(executable)?;
    if component == "all" {
        let mut failed = false;
        for (component, result) in desktop_integration::install_all(&executable) {
            match result {
                Ok(outcome) => report_desktop_outcome(&outcome),
                Err(error) => {
                    failed = true;
                    eprintln!(
                        "{}: failed: {}",
                        component.as_str(),
                        desktop_error_text(&error)
                    );
                }
            }
        }
        if failed {
            anyhow::bail!("{}", desktop_all_failed_text());
        }
        return Ok(());
    }
    let component = desktop_component(component)?;
    match desktop_integration::install(component, &executable) {
        Ok(outcome) => {
            report_desktop_outcome(&outcome);
            Ok(())
        }
        Err(error) => {
            eprintln!(
                "{}: failed: {}",
                component.as_str(),
                desktop_error_text(&error)
            );
            anyhow::bail!("{}", desktop_all_failed_text());
        }
    }
}

fn run_desktop_uninstall(component: &str) -> anyhow::Result<()> {
    if component == "all" {
        let mut failed = false;
        for (component, result) in desktop_integration::uninstall_all() {
            match result {
                Ok(outcome) => report_desktop_outcome(&outcome),
                Err(error) => {
                    failed = true;
                    eprintln!(
                        "{}: failed: {}",
                        component.as_str(),
                        desktop_error_text(&error)
                    );
                }
            }
        }
        if failed {
            anyhow::bail!("{}", desktop_all_failed_text());
        }
        return Ok(());
    }
    let component = desktop_component(component)?;
    match desktop_integration::uninstall(component) {
        Ok(outcome) => {
            report_desktop_outcome(&outcome);
            Ok(())
        }
        Err(error) => {
            eprintln!(
                "{}: failed: {}",
                component.as_str(),
                desktop_error_text(&error)
            );
            anyhow::bail!("{}", desktop_all_failed_text());
        }
    }
}

fn run_desktop_status(component: &str, json: bool) -> anyhow::Result<()> {
    let component = desktop_component(component)?;
    let payload = match component {
        Component::Desktop => {
            let status = desktop_integration::desktop_status()
                .map_err(|error| anyhow::anyhow!(desktop_error_text(&error)))?;
            if json {
                serde_json::json!({
                    "component": "desktop",
                    "entry": status.entry,
                    "icon": status.icon,
                    "entry_present": status.entry_present,
                })
            } else {
                println!(
                    "desktop: entry={} icon={} present={}",
                    status.entry, status.icon, status.entry_present
                );
                return Ok(());
            }
        }
        Component::Portal => {
            let status = desktop_integration::portal_status()
                .map_err(|error| anyhow::anyhow!(desktop_error_text(&error)))?;
            if json {
                serde_json::json!({
                    "component": "portal",
                    "configured": status.configured,
                    "installed": status.has_installation,
                })
            } else {
                println!(
                    "portal: configured={} installed={}",
                    status.configured, status.has_installation
                );
                return Ok(());
            }
        }
        Component::FileManager => {
            let status = desktop_integration::file_manager_status()
                .map_err(|error| anyhow::anyhow!(desktop_error_text(&error)))?;
            if json {
                serde_json::json!({
                    "component": "file-manager",
                    "default": status.default,
                    "service": status.has_service,
                    "installed": status.has_installation,
                    "desktop_entry": status.desktop_entry,
                })
            } else {
                println!(
                    "file-manager: default={} service={} installed={} desktop-entry={}",
                    status.default,
                    status.has_service,
                    status.has_installation,
                    status.desktop_entry
                );
                return Ok(());
            }
        }
        Component::Noctalia => {
            let status = desktop_integration::noctalia_status()
                .map_err(|error| anyhow::anyhow!(desktop_error_text(&error)))?;
            if json {
                serde_json::json!({
                    "component": "noctalia",
                    "template": status.template,
                    "registered": status.registered,
                })
            } else {
                println!(
                    "noctalia: template={} registered={}",
                    status.template, status.registered
                );
                return Ok(());
            }
        }
    };
    let mut output = serde_json::to_vec(&payload)?;
    output.push(b'\n');
    std::io::Write::write_all(&mut std::io::stdout().lock(), &output)?;
    Ok(())
}

fn desktop_component(value: &str) -> anyhow::Result<Component> {
    Component::parse(value).ok_or_else(|| {
        anyhow::anyhow!(
            "{}",
            if locale_is_chinese() {
                format!(
                    "未知的桌面集成分量：{value}；可用 desktop、portal、file-manager、noctalia、all"
                )
            } else {
                format!(
                    "unknown desktop integration component: {value}; use desktop, portal, file-manager, noctalia, or all"
                )
            }
        )
    })
}

fn resolve_gui_executable(explicit: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    if let Some(sibling) = std::env::current_exe().ok().and_then(|executable| {
        executable
            .parent()
            .map(|directory| directory.join("knowcraft"))
    }) {
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let candidate = directory.join("knowcraft");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    anyhow::bail!(
        "{}",
        if locale_is_chinese() {
            "找不到 knowcraft 可执行文件；请用 --executable 指定"
        } else {
            "could not locate the knowcraft executable; pass --executable"
        }
    )
}

fn report_desktop_outcome(outcome: &desktop_integration::Outcome) {
    println!(
        "{}: {}",
        outcome.component.as_str(),
        desktop_message_text(&outcome.message)
    );
    if let Some(warning) = outcome.warning.as_ref() {
        eprintln!(
            "{}: warning: {}",
            outcome.component.as_str(),
            desktop_message_text(warning)
        );
    }
}

fn locale_is_chinese() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("zh"))
}

fn desktop_detail<'a>(error: &'a DesktopError, key: &str) -> &'a str {
    error.details().get(key).unwrap_or_default()
}

fn desktop_message_detail<'a>(message: &'a DesktopMessage, key: &str) -> &'a str {
    message.details().get(key).unwrap_or_default()
}

fn desktop_error_text(error: &DesktopError) -> String {
    if !locale_is_chinese() {
        return error.english().to_owned();
    }
    match error.code() {
        ErrorCode::Io => {
            let path = desktop_detail(error, "path");
            let detail = desktop_detail(error, "error");
            if path.is_empty() {
                format!("文件操作失败：{detail}")
            } else {
                format!("文件操作失败：{path}（{detail}）")
            }
        }
        ErrorCode::InvalidExecutable => {
            let path = desktop_detail(error, "path");
            if path.is_empty() {
                "Knowcraft 可执行文件无效".to_owned()
            } else {
                format!("Knowcraft 可执行文件无效：{path}")
            }
        }
        ErrorCode::PortalConfigParse => "无法解析门户配置".to_owned(),
        ErrorCode::PortalConfigWrite => "无法写入门户配置".to_owned(),
        ErrorCode::PortalServiceConflict => "门户服务与其他提供者冲突".to_owned(),
        ErrorCode::FileManagerConflict => {
            format!(
                "已存在其他用户级 FileManager1 提供者：{}",
                desktop_detail(error, "path")
            )
        }
        ErrorCode::DesktopEntryMissing => "请先安装 desktop 入口：kc install desktop".to_owned(),
        ErrorCode::CommandUnavailable => {
            format!("找不到命令：{}", desktop_detail(error, "command"))
        }
        ErrorCode::CommandFailed => {
            let command = desktop_detail(error, "command");
            if command.is_empty() {
                "系统命令执行失败".to_owned()
            } else {
                format!("系统命令执行失败：{command}")
            }
        }
        ErrorCode::InvalidState => "安装状态无效".to_owned(),
        ErrorCode::RestoreUnavailable => "无法恢复安装前的文件".to_owned(),
    }
}

fn desktop_message_text(message: &DesktopMessage) -> String {
    if !locale_is_chinese() {
        return message.english().to_owned();
    }
    match message.code() {
        MessageCode::DesktopInstalled => "已安装 desktop 入口与图标".to_owned(),
        MessageCode::DesktopUninstalled => "已移除 desktop 入口与图标".to_owned(),
        MessageCode::PortalInstalled => "已安装文件选择器后端".to_owned(),
        MessageCode::PortalUninstalled => "已移除文件选择器后端".to_owned(),
        MessageCode::FileManagerInstalled => "已将 Knowcraft 设为默认文件管理器".to_owned(),
        MessageCode::FileManagerUninstalled => {
            let restored = desktop_message_detail(message, "restored");
            if restored.is_empty() {
                "已移除默认文件管理器集成".to_owned()
            } else {
                format!("已移除默认文件管理器集成，恢复为：{restored}")
            }
        }
        MessageCode::NoctaliaInstalled => {
            let path = desktop_message_detail(message, "path");
            if path.is_empty() {
                "已安装 noctalia 用户模板".to_owned()
            } else {
                format!("已安装 noctalia 用户模板：{path}")
            }
        }
        MessageCode::NoctaliaUninstalled => "已移除 noctalia 用户模板".to_owned(),
        MessageCode::NoctaliaFilesPreserved => "模板文件在安装后被改过，已保留".to_owned(),
        MessageCode::PortalRestartWarning => {
            "门户服务未能完全重启，注销并重新登录后再测试".to_owned()
        }
        MessageCode::DesktopFilesPreserved => "安装后修改过的文件已保留".to_owned(),
    }
}

fn desktop_all_failed_text() -> &'static str {
    if locale_is_chinese() {
        "部分桌面集成操作失败"
    } else {
        "some desktop integration operations failed"
    }
}

fn run_activate_group(cmd: &ActivateCmd) -> anyhow::Result<()> {
    let ActivateCmd::Dbus {
        component,
        no_frontend,
    } = cmd;
    let components = match component.as_deref() {
        None | Some("all") => vec![Component::Portal, Component::FileManager],
        Some(value) => {
            let component = desktop_component(value)?;
            if matches!(component, Component::Desktop | Component::Noctalia) {
                anyhow::bail!(
                    "{}",
                    if locale_is_chinese() {
                        format!("{} 分量没有对应的 D-Bus 服务", component.as_str())
                    } else {
                        format!("the {} component has no D-Bus service", component.as_str())
                    }
                );
            }
            vec![component]
        }
    };
    let mut failed = false;
    for component in components {
        match desktop_integration::activate(component) {
            Ok(activation) => {
                let state = match activation.state {
                    knowcraft_core::desktop_integration::ActivationState::Started => {
                        if locale_is_chinese() {
                            "已启动"
                        } else {
                            "started"
                        }
                    }
                    knowcraft_core::desktop_integration::ActivationState::AlreadyRunning => {
                        if locale_is_chinese() {
                            "已在运行"
                        } else {
                            "already running"
                        }
                    }
                };
                match activation.pid {
                    Some(pid) => println!("{}: {} pid={pid}", component.as_str(), state),
                    None => println!("{}: {}", component.as_str(), state),
                }
            }
            Err(error) => {
                failed = true;
                eprintln!(
                    "{}: failed: {}",
                    component.as_str(),
                    desktop_error_text(&error)
                );
            }
        }
    }
    if !no_frontend {
        match desktop_integration::refresh_portal_frontend() {
            Ok(refresh) => {
                let state = if refresh.previous_pid.is_some() {
                    if locale_is_chinese() {
                        "已重启"
                    } else {
                        "restarted"
                    }
                } else if locale_is_chinese() {
                    "已启动"
                } else {
                    "started"
                };
                match (refresh.pid, refresh.previous_pid) {
                    (Some(pid), Some(previous)) => {
                        println!("frontend: {state} pid={pid} (previous={previous})");
                    }
                    (Some(pid), None) => println!("frontend: {state} pid={pid}"),
                    (None, _) => println!("frontend: {state}"),
                }
            }
            Err(error) => {
                failed = true;
                eprintln!("frontend: failed: {}", desktop_error_text(&error));
            }
        }
    }
    if failed {
        anyhow::bail!("{}", desktop_all_failed_text());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use knowcraft_core::sendto::ProviderSummary;

    #[test]
    fn dated_folder_creation_numbers_collisions() {
        let root = std::env::temp_dir().join(format!("kc-mkdir-date-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("inbox")).unwrap();
        let store = Store::open(&root).unwrap();
        let ops = file_ops(&store, &root).unwrap();
        let day = knowcraft_core::util::date_folder_name().unwrap();
        let parent = root.join("inbox");

        let first = create_dated_folder(&ops, &parent).unwrap();
        assert_eq!(first.file_name().unwrap().to_string_lossy(), day);
        let second = create_dated_folder(&ops, &parent).unwrap();
        assert_eq!(
            second.file_name().unwrap().to_string_lossy(),
            format!("{day} (2)")
        );
        assert!(first.is_dir() && second.is_dir());
        std::fs::remove_dir_all(&root).ok();
    }

    fn sample() -> Vec<ProviderSummary> {
        vec![
            ProviderSummary {
                id: "a".into(),
                name: "Alpha".into(),
            },
            ProviderSummary {
                id: "b".into(),
                name: "Beta".into(),
            },
        ]
    }

    #[test]
    fn renders_provider_list_as_lines() {
        let output = render_provider_list(&sample(), false).expect("render");
        assert_eq!(
            String::from_utf8(output).expect("utf8"),
            "a\tAlpha\nb\tBeta\n"
        );
    }

    #[test]
    fn renders_provider_list_as_json() {
        let output = render_provider_list(&sample(), true).expect("render");
        let value: serde_json::Value = serde_json::from_slice(&output).expect("json");
        assert_eq!(
            value,
            serde_json::json!([
                {"id": "a", "name": "Alpha"},
                {"id": "b", "name": "Beta"}
            ])
        );
    }

    #[test]
    fn renders_empty_provider_list() {
        let lines = render_provider_list(&[], false).expect("render");
        assert!(lines.is_empty());
        let json = render_provider_list(&[], true).expect("render");
        assert_eq!(json, b"[]\n");
    }

    fn ls_entries() -> Vec<knowcraft_core::listing::DirectoryEntry> {
        vec![
            knowcraft_core::listing::DirectoryEntry {
                path: PathBuf::from("/work/notes/a.md"),
                title: "Alpha".into(),
                registered: Some(true),
            },
            knowcraft_core::listing::DirectoryEntry {
                path: PathBuf::from("/work/notes/b.md"),
                title: "b.md".into(),
                registered: Some(false),
            },
            knowcraft_core::listing::DirectoryEntry {
                path: PathBuf::from("/work/notes/sub"),
                title: "sub".into(),
                registered: None,
            },
        ]
    }

    #[test]
    fn renders_ls_as_relative_lines() {
        let output =
            render_ls(&ls_entries(), std::path::Path::new("/work"), false, false).expect("render");
        assert_eq!(
            String::from_utf8(output).expect("utf8"),
            "notes/a.md: Alpha\nnotes/b.md: b.md [unregistered]\nnotes/sub: sub\n"
        );
    }

    #[test]
    fn renders_ls_as_json_and_jsonl() {
        let json =
            render_ls(&ls_entries(), std::path::Path::new("/work"), true, false).expect("render");
        let value: serde_json::Value = serde_json::from_slice(&json).expect("json");
        assert_eq!(value[0]["path"], "notes/a.md");
        assert_eq!(value[0]["registered"], true);
        assert!(value[2].get("registered").is_none());

        let lines =
            render_ls(&ls_entries(), std::path::Path::new("/work"), false, true).expect("render");
        let text = String::from_utf8(lines).expect("utf8");
        assert_eq!(text.lines().count(), 3);
        assert!(text
            .lines()
            .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok()));
    }

    #[test]
    fn ls_paths_outside_cwd_stay_absolute() {
        let entries = vec![knowcraft_core::listing::DirectoryEntry {
            path: PathBuf::from("/elsewhere/a.md"),
            title: "a.md".into(),
            registered: Some(false),
        }];
        let output =
            render_ls(&entries, std::path::Path::new("/work"), false, false).expect("render");
        assert_eq!(
            String::from_utf8(output).expect("utf8"),
            "/elsewhere/a.md: a.md [unregistered]\n"
        );
    }

    /// `-h` 只显示摘要，`--help` 显示摘要与细节；每个命令都要有两份。
    #[test]
    fn every_command_documents_longer_help() {
        use clap::CommandFactory;

        fn check(command: &clap::Command, path: &str) {
            assert!(
                command.get_long_about().is_some(),
                "{path} lacks long_about"
            );
            for sub in command.get_subcommands() {
                // clap 生成的 help 子命令没有长描述，不在检查范围内。
                if sub.get_name() != "help" {
                    check(sub, format!("{path} {}", sub.get_name()).as_str());
                }
            }
        }

        let mut cmd = Cli::command();
        check(&cmd, "kc");
        let short = cmd.clone().render_help().to_string();
        let long = cmd.render_long_help().to_string();
        assert!(
            long.len() > short.len(),
            "`--help` must tell more than `-h`"
        );
    }

    /// 每个参数都要有 help 文本，否则 `--help` 里只留下一个空行。
    #[test]
    fn every_argument_documents_help() {
        use clap::CommandFactory;

        fn check(command: &clap::Command, path: &str) {
            for arg in command.get_arguments() {
                assert!(
                    arg.get_help().is_some(),
                    "{path} argument {} lacks help",
                    arg.get_id()
                );
            }
            for sub in command.get_subcommands() {
                if sub.get_name() != "help" {
                    check(sub, format!("{path} {}", sub.get_name()).as_str());
                }
            }
        }

        check(&Cli::command(), "kc");
    }

    /// `kc doc-server list` 的文本模式：每行 `扩展名<TAB>后端`，条数与 core 的清单一致。
    #[test]
    fn renders_format_list_as_lines() {
        let output = render_format_list(false, false).expect("render");
        let text = String::from_utf8(output).expect("utf8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines.len(),
            knowcraft_core::viewer::formats::supported_extensions().count()
        );
        assert_eq!(lines[0], "pdf\tpdf");
        assert!(lines.iter().all(|line| line.split('\t').count() == 2));
    }

    #[test]
    fn renders_format_list_as_json_and_jsonl() {
        let expected = knowcraft_core::viewer::formats::supported_extensions().count();

        let output = render_format_list(true, false).expect("render");
        let value: serde_json::Value = serde_json::from_slice(&output).expect("json");
        let items = value.as_array().expect("array");
        assert_eq!(items.len(), expected);
        assert_eq!(
            items[0],
            serde_json::json!({"extension": "pdf", "backend": "pdf"})
        );

        let output = render_format_list(false, true).expect("render");
        let text = String::from_utf8(output).expect("utf8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), expected);
        assert!(lines
            .iter()
            .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok()));
    }

    /// 旧式 `kc doc-server [LOGFILE]` 必须仍然解析成 run，edoc-tools 依赖它。
    #[test]
    fn doc_server_keeps_legacy_positional_invocation() {
        use clap::Parser;

        let cli = Cli::try_parse_from(["kc", "doc-server", "/tmp/kc.log"]).expect("legacy");
        match cli.cmd {
            Cmd::DocServer { cmd, error_log } => {
                assert!(cmd.is_none());
                assert_eq!(error_log.as_deref(), Some("/tmp/kc.log"));
            }
            _ => panic!("unexpected command"),
        }

        let cli = Cli::try_parse_from(["kc", "doc-server", "list", "--json"]).expect("list");
        match cli.cmd {
            Cmd::DocServer {
                cmd: Some(DocServerCmd::List { json, jsonl }),
                error_log,
            } => {
                assert!(json && !jsonl);
                assert!(error_log.is_none());
            }
            _ => panic!("unexpected command"),
        }

        let cli = Cli::try_parse_from(["kc", "doc-server", "run", "/tmp/kc.log"]).expect("run");
        match cli.cmd {
            Cmd::DocServer {
                cmd: Some(DocServerCmd::Run { error_log }),
                ..
            } => assert_eq!(error_log.as_deref(), Some("/tmp/kc.log")),
            _ => panic!("unexpected command"),
        }
    }
}
