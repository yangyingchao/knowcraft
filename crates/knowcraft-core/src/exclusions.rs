// SPDX-License-Identifier: MIT
//! 索引与登记排除规则：内置清单加用户 glob，判定路径是否不入库、不索引。
//!
//! 用户项一律按排除语义解释：无论是否以 `!` 开头，构建时都补 `!` 前缀再交给
//! `ignore::overrides`。照搬 gitignore 语义会让不带 `!` 的项变成白名单
//! （除它之外全部排除），这个入口必须避开。

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use ignore::overrides::{Override, OverrideBuilder};

use crate::config::Config;

/// 内置排除清单：工具缓存目录加 `.git`，与 GUI 全局搜索的剪枝清单同源。
pub const BUILTIN_INDEX_EXCLUSIONS: [&str; 15] = [
    "!**/.git/",
    "!**/.cache/",
    "!**/.cargo/registry/",
    "!**/.cargo/git/",
    "!**/.rustup/downloads/",
    "!**/.gradle/caches/",
    "!**/.gradle/wrapper/dists/",
    "!**/.m2/repository/",
    "!**/.npm/_cacache/",
    "!**/.bun/install/cache/",
    "!**/go/pkg/mod/",
    "!**/node_modules/",
    "!**/target/",
    "!**/.venv/",
    "!**/__pycache__/",
];

/// 缓存有效期：规则变更后最多 1 秒生效。
const CACHE_TTL: Duration = Duration::from_secs(1);

/// 进程级缓存：数据目录、构建时刻与集合。
static CACHE: Mutex<Option<(PathBuf, Instant, Arc<IndexExclusions>)>> = Mutex::new(None);

/// 判定结果集：内置清单加用户项。
pub struct IndexExclusions {
    data_dir: PathBuf,
    overrides: Override,
}

impl IndexExclusions {
    /// 取当前生效的排除集合；同一数据目录在 TTL 内复用缓存。
    ///
    /// 读设置文件失败时只含内置清单，不返回错误：判定用在 watcher 热路径上，
    /// 配置故障不该让文件事件失败。
    pub fn current(data_dir: &Path) -> Arc<IndexExclusions> {
        {
            let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
            if let Some((cached_dir, built_at, exclusions)) = cache.as_ref() {
                if cached_dir == data_dir && built_at.elapsed() < CACHE_TTL {
                    return exclusions.clone();
                }
            }
        }
        let settings = Config::settings_path();
        let exclusions = Arc::new(IndexExclusions::from_settings(&settings, data_dir));
        let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
        *cache = Some((data_dir.to_path_buf(), Instant::now(), exclusions.clone()));
        exclusions
    }

    /// 按指定设置文件构建，供测试与一次性读取使用。
    pub fn from_settings(settings: &Path, data_dir: &Path) -> IndexExclusions {
        let user = Config::index_exclusions_at(settings).unwrap_or_else(|error| {
            eprintln!(
                "exclusions: reading {} failed: {error}",
                settings.display()
            );
            Vec::new()
        });
        IndexExclusions::build(data_dir, &user)
    }

    fn build(data_dir: &Path, user: &[String]) -> IndexExclusions {
        let mut builder = OverrideBuilder::new(data_dir);
        for pattern in BUILTIN_INDEX_EXCLUSIONS {
            if let Err(error) = builder.add(pattern) {
                eprintln!("exclusions: builtin pattern {pattern} rejected: {error}");
            }
        }
        for item in user {
            let pattern = format!("!{}", item.trim().trim_start_matches('!'));
            if pattern == "!" {
                continue;
            }
            if let Err(error) = builder.add(&pattern) {
                eprintln!("exclusions: skipping user entry {item}: {error}");
            }
        }
        let overrides = builder.build().unwrap_or_else(|error| {
            eprintln!("exclusions: building the matcher failed: {error}");
            Override::empty()
        });
        IndexExclusions {
            data_dir: data_dir.to_path_buf(),
            overrides,
        }
    }

    /// 路径是否被排除。库外路径一律不算排除。
    ///
    /// 逐级判定路径自身与它的祖先目录：`ignore` 的 override 匹配只看单个路径，
    /// 目录剪枝由 walker 负责，这里必须自己回溯祖先，否则 `**/.git/`
    /// 命中了目录本身、漏掉目录里的文件。
    pub fn is_excluded(&self, path: &Path, is_dir: bool) -> bool {
        if !path.starts_with(&self.data_dir) {
            return false;
        }
        path.ancestors()
            .take_while(|candidate| candidate.starts_with(&self.data_dir))
            .any(|candidate| {
                let candidate_is_dir = candidate != path || is_dir;
                self.overrides.matched(candidate, candidate_is_dir).is_ignore()
            })
    }
}
