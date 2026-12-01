// SPDX-License-Identifier: MIT
//! 清理数据库中的失效条目。
//!
//! 遍历数据库全部文档，检查对应文件是否仍存在；文件已被外部删除的文档
//! 连同其关联子表行与索引条目一并移除。隐藏路径与命中排除规则的记录同样
//! 删除：这些路径不再入库，遗留记录属于历史遗留，删除只动记录与索引条目，
//! 不动磁盘文件。删除完成后对索引做单向对账，清掉历史遗留的孤儿条目并为
//! 路径复用条目补建索引。GUI 与 CLI 均调用本模块，通过 [`CleanupProgress`]
//! 回调汇报进度。
//!
//! 存在性判定做了批量优化，避免逐个文件 stat：文件所属目录整体缺失时，
//! 该目录下所有记录直接判定失效，不再对每个文件逐一查盘；目录存在性结果
//! 带缓存，同一目录及其子目录在扫描中只 stat 一次。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::exclusions::IndexExclusions;
use crate::index::Index;
use crate::indexer::Indexer;
use crate::store::Store;

/// 单次扫描中的进度快照，供调用方（GUI 进度条、CLI 输出）展示。
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanupProgress {
    /// 已扫描的文档数。
    pub scanned: usize,
    /// 本次扫描的文档总数。
    pub total: usize,
    /// 已删除的失效条目数。
    pub removed: usize,
}

/// 清理结果统计。
#[derive(Debug, Default)]
pub struct CleanupReport {
    /// 扫描的文档总数。
    pub scanned: usize,
    /// 删除的失效条目数。
    pub removed: usize,
    /// 对账时从索引移除的孤儿条目数。
    pub index_removed: usize,
    /// 对账时因路径复用而重建的条目数。
    pub reindexed: usize,
}

/// 扫描并清理数据库中文件已不存在的文档。
///
/// 进度回调按千分比粒度触发：每跨一个千分点（约总进度的 0.1%）调用一次
/// `on_progress`，回调参数为当前进度快照，避免对每一条记录都回调造成开销。
/// 返回清理统计。删除动作同时清理数据库行与全文索引条目。
pub fn cleanup_documents(
    store: &Store,
    index: &Index,
    exclusions: &IndexExclusions,
    mut on_progress: impl FnMut(&CleanupProgress),
) -> Result<CleanupReport> {
    let docs = store.list_documents()?;
    // 回收站记录由回收站语义管理，不在这里判定；隐藏路径与命中排除规则的
    // 记录一律删除。
    let docs: Vec<_> = docs
        .into_iter()
        .filter(|d| d.lifecycle != "trashed")
        .collect();
    let total = docs.len();
    let mut processed = 0usize;
    let mut removed_ids: Vec<i64> = Vec::new();
    let mut last_pct = 0usize;
    let mut dir_cache: HashMap<PathBuf, bool> = HashMap::new();
    for doc in docs {
        let path = Path::new(&doc.path);
        // 隐藏判定不查盘，先短路；排除判定传 false，记录指向的都是文件。
        let ignored =
            crate::util::is_hidden_path(path) || exclusions.is_excluded(path, false);
        let live = !ignored && file_is_live(path, &mut dir_cache);
        if !live {
            removed_ids.push(doc.id);
        }
        processed += 1;
        // 千分比粒度回调：每跨一个千分点（约 0.1%）触发一次。
        if let Some(pct) = processed
            .checked_mul(1000)
            .and_then(|v| v.checked_div(total))
        {
            if pct > last_pct {
                on_progress(&CleanupProgress {
                    scanned: processed,
                    total,
                    removed: removed_ids.len(),
                });
                last_pct = pct;
            }
        }
    }
    // 先移除索引，再删数据库行：中断时留下“有记录无索引”，可由重建恢复；
    // 顺序相反会留下指向已删除记录的索引孤儿。
    index.apply(&removed_ids, &[])?;
    for id in &removed_ids {
        store.delete_document(*id)?;
    }
    // 单向对账清掉历史遗留的索引孤儿，并为路径复用条目补建索引。
    let reconcile = Indexer::new(store.clone(), index.clone()).reconcile()?;
    Ok(CleanupReport {
        scanned: total,
        removed: removed_ids.len(),
        index_removed: reconcile.index_removed,
        reindexed: reconcile.reindexed,
    })
}

/// 判断文件是否仍存在。目录整体缺失时直接判定失效，不 stat 文件本身。
fn file_is_live(path: &Path, dir_cache: &mut HashMap<PathBuf, bool>) -> bool {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => {
            if dir_exists(dir, dir_cache) {
                path.exists()
            } else {
                false
            }
        }
        // 根级路径（无父目录），只能直接查文件。
        _ => path.exists(),
    }
}

/// 判断目录是否存在，带缓存。存在的结果向上传播到所有祖先，整目录缺失时
/// 其子目录经祖先链即可判定失效，避免对子目录逐一查盘。
fn dir_exists(dir: &Path, cache: &mut HashMap<PathBuf, bool>) -> bool {
    // 沿祖先链向上查找已知不存在的目录，命中则本目录必不存在，省一次查盘。
    let mut cur = dir.to_path_buf();
    while let Some(parent) = cur.parent() {
        if !parent.as_os_str().is_empty() {
            if cache.get(&cur) == Some(&false) {
                cache.insert(dir.to_path_buf(), false);
                return false;
            }
            cur = parent.to_path_buf();
        } else {
            break;
        }
    }

    let exists = dir.is_dir();
    cache.insert(dir.to_path_buf(), exists);
    if exists {
        // 向上传播存在标记，避免后续对祖先目录重复查盘。
        let mut anc = dir.parent();
        while let Some(p) = anc {
            if !p.as_os_str().is_empty() {
                cache.insert(p.to_path_buf(), true);
            }
            anc = p.parent();
        }
    }
    exists
}
