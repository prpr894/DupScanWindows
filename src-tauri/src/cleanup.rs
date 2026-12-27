use crate::{archive::Members, hash, model::*, platform};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub id: u32,
    pub path: String,
    pub size: u64,
    pub time: u64,
    pub success: bool,
    pub message: String,
}
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CleanupResult {
    pub entries: Vec<LogEntry>,
    pub warning: Option<String>,
}

pub fn history(path: &Path) -> Result<Vec<LogEntry>, String> {
    use std::io::{Seek, SeekFrom};
    if !path.exists() {
        return Ok(vec![]);
    }
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let length = f.metadata().map_err(|e| e.to_string())?.len();
    f.seek(SeekFrom::Start(length.saturating_sub(1024 * 1024)))
        .map_err(|e| e.to_string())?;
    Ok(BufReader::new(f)
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_slice(&line).ok())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .take(500)
        .collect())
}
struct Verified {
    // Keep the handle open throughout the operation, including each batch's survivor.
    _handle: File,
    full: Option<[u8; 32]>,
}

fn verify(item: &FileItem, keep: bool, mode: Mode) -> Result<Verified, String> {
    if !keep {
        platform::safe_target(item)?;
    }
    let mut file = platform::checked_open(item, keep)?;
    let full = if mode == Mode::Exact {
        let digest = hash::full(&mut file, &Control::default(), false)?;
        if Some(digest) != item.full {
            return Err("完整哈希已改变，请重新扫描".into());
        }
        Some(digest)
    } else {
        None
    };
    if platform::stamp(&file, item.size, item.stamp.mtime)? != item.stamp {
        return Err("文件在检查中发生变化".into());
    }
    Ok(Verified {
        _handle: file,
        full,
    })
}

/// There is intentionally no path-taking delete command and no permanent-delete fallback.
pub fn recycle(
    report: &Report,
    removed: &HashSet<u32>,
    ids: &[u32],
    log_path: &Path,
) -> Result<CleanupResult, String> {
    let selected: HashSet<_> = ids.iter().copied().collect();
    if selected.is_empty() || selected.len() != ids.len() || !removed.is_disjoint(&selected) {
        return Err("选择为空、重复或已失效".into());
    }
    let mut plan = vec![];
    let mut count = 0;
    let mut groups = HashSet::new();
    let mut members = Members::default();
    for group in &report.groups {
        if !groups.insert(group.id) {
            return Err("结果中存在重复组号，已中止清理".into());
        }
        for item in &group.files {
            members.check_cleanup_member(item)?;
        }
        let (targets, others): (Vec<_>, Vec<_>) = group
            .files
            .iter()
            .filter(|f| !removed.contains(&f.id))
            .partition(|f| selected.contains(&f.id));
        if targets.is_empty() {
            continue;
        }
        if others.is_empty() {
            return Err("每组必须至少保留一个文件".into());
        }
        // Check the entire plan before any move, even for an in-memory report
        // or one loaded before the archive consistency checks were introduced.
        if report.mode == Mode::Exact {
            let first = others[0];
            if first.full.is_none()
                || group
                    .files
                    .iter()
                    .any(|f| f.size != first.size || f.full != first.full)
            {
                return Err("精确重复组的文件大小或完整哈希不一致，已中止清理".into());
            }
        }
        count += targets.len();
        plan.push((targets, others));
    }
    if count != selected.len() {
        return Err("只能处理当前扫描结果中的文件".into());
    }
    drop((members, groups));
    let mut log = OpenOptions::new()
        .append(true)
        .create(true)
        .open(log_path)
        .map_err(|e| format!("无法写入操作记录，清理已取消 · {e}"))?;
    let mut result = CleanupResult {
        entries: vec![],
        warning: None,
    };
    for (targets, others) in plan {
        // Keep an open, read-locked verified survivor for the whole batch, including partial failures.
        let survivor = others
            .into_iter()
            .find_map(|f| verify(f, true, report.mode).ok());
        for item in targets {
            let operation = (|| {
                let retained = survivor
                    .as_ref()
                    .ok_or("组内保留项已丢失、变化或不可读取，整组已保护")?;
                let target = verify(item, false, report.mode)?;
                if target.full != retained.full {
                    return Err("待清理文件与已复核的保留项内容不同".into());
                }
                platform::safe_target(item)?;
                // Reopen by path after the potentially long verification read.
                let _current = platform::checked_open(item, false)?;
                let moved = trash::delete(&item.path).map_err(|e| format!("移入回收站失败 · {e}"));
                drop(target);
                moved
            })();
            let entry = LogEntry {
                time: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
                path: item.path.clone(),
                id: item.id,
                size: item.size,
                success: operation.is_ok(),
                message: operation
                    .err()
                    .unwrap_or_else(|| "已移入回收站".to_string()),
            };
            let write = writeln!(
                log,
                "{}",
                serde_json::to_string(&entry).map_err(|e| e.to_string())?
            );
            result.entries.push(entry);
            if let Err(e) = write {
                result.warning = Some(format!("记录写入失败，其余操作已停止 · {e}"));
                return Ok(result);
            }
        }
    }
    Ok(result)
}
