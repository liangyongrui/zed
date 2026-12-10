use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use gpui::{AppContext as _, Context, EntityId};
use language::BufferEvent;
use project::buffer_store::BufferStoreEvent;
use serde::{Deserialize, Serialize};
use util::ResultExt as _;
use workspace::Workspace;

pub const MAX_SNAPSHOTS_PER_FILE: usize = 50;
pub const MAX_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalHistoryEntry {
    pub id: String,
    pub timestamp_secs: i64,
    pub byte_len: usize,
    pub line_count: usize,
    pub content_hash: u64,
}

pub fn default_root() -> PathBuf {
    paths::data_dir().join("local_history")
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn file_bucket_dir(root: &Path, abs_path: &Path) -> PathBuf {
    let path_str = abs_path.to_string_lossy();
    let hash = fnv1a_64(path_str.as_bytes());
    root.join(format!("{hash:016x}"))
}

fn index_path(bucket_dir: &Path) -> PathBuf {
    bucket_dir.join("index.json")
}

fn snapshot_path(bucket_dir: &Path, id: &str) -> PathBuf {
    bucket_dir.join(format!("{id}.snap"))
}

pub fn list_snapshots(root: &Path, abs_path: &Path) -> Result<Vec<LocalHistoryEntry>> {
    let bucket = file_bucket_dir(root, abs_path);
    let idx_file = index_path(&bucket);
    if !idx_file.exists() {
        return Ok(Vec::new());
    }
    let data = std::fs::read_to_string(&idx_file)
        .with_context(|| format!("reading local history index {}", idx_file.display()))?;
    let mut entries: Vec<LocalHistoryEntry> = serde_json::from_str(&data).unwrap_or_default();
    entries.retain(|entry| snapshot_path(&bucket, &entry.id).exists());
    entries.sort_by(|a, b| {
        b.timestamp_secs
            .cmp(&a.timestamp_secs)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(entries)
}

pub fn read_snapshot(root: &Path, abs_path: &Path, id: &str) -> Result<String> {
    let bucket = file_bucket_dir(root, abs_path);
    let file = snapshot_path(&bucket, id);
    std::fs::read_to_string(&file)
        .with_context(|| format!("reading local history snapshot {}", file.display()))
}

pub fn record_snapshot(
    root: &Path,
    abs_path: &Path,
    content: &str,
) -> Result<Option<LocalHistoryEntry>> {
    record_snapshot_with_limit(root, abs_path, content, MAX_SNAPSHOTS_PER_FILE)
}

fn record_snapshot_with_limit(
    root: &Path,
    abs_path: &Path,
    content: &str,
    max_snapshots: usize,
) -> Result<Option<LocalHistoryEntry>> {
    if content.len() > MAX_SNAPSHOT_BYTES {
        return Ok(None);
    }

    let content_hash = fnv1a_64(content.as_bytes());
    let bucket = file_bucket_dir(root, abs_path);
    let mut entries = list_snapshots(root, abs_path).unwrap_or_default();

    if entries
        .first()
        .is_some_and(|latest| latest.content_hash == content_hash)
    {
        return Ok(None);
    }

    std::fs::create_dir_all(&bucket)
        .with_context(|| format!("creating local history bucket {}", bucket.display()))?;

    let now_duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let timestamp_secs = now_duration.as_secs() as i64;
    let id = format!("{}-{:08x}", now_duration.as_millis(), content_hash & 0xffff_ffff);
    let entry = LocalHistoryEntry {
        id: id.clone(),
        timestamp_secs,
        byte_len: content.len(),
        line_count: content.lines().count().max(usize::from(!content.is_empty())),
        content_hash,
    };

    let snap_file = snapshot_path(&bucket, &id);
    std::fs::write(&snap_file, content.as_bytes())
        .with_context(|| format!("writing local history snapshot {}", snap_file.display()))?;

    entries.insert(0, entry.clone());
    if entries.len() > max_snapshots {
        for stale in entries.drain(max_snapshots..) {
            let _ = std::fs::remove_file(snapshot_path(&bucket, &stale.id));
        }
    }

    let tmp_idx = bucket.join("index.json.tmp");
    let idx_json = serde_json::to_string(&entries)?;
    std::fs::write(&tmp_idx, idx_json)?;
    std::fs::rename(&tmp_idx, index_path(&bucket))?;

    Ok(Some(entry))
}

pub fn register_local_history_recorder(workspace: &mut Workspace, cx: &mut Context<Workspace>) {
    let project = workspace.project().clone();
    let buffer_store = project.read(cx).buffer_store().clone();
    let observed_buffers = std::rc::Rc::new(std::cell::RefCell::new(HashSet::<EntityId>::new()));

    let attach_buffer = {
        let observed_buffers = observed_buffers.clone();
        move |buffer: gpui::Entity<language::Buffer>, cx: &mut Context<Workspace>| {
            let id = buffer.entity_id();
            if !observed_buffers.borrow_mut().insert(id) {
                return;
            }
            cx.subscribe(&buffer, move |_, buffer, event: &BufferEvent, cx| {
                if !matches!(event, BufferEvent::Saved) {
                    return;
                }
                let (abs_path, text) = {
                    let buffer_ref = buffer.read(cx);
                    if buffer_ref.len() > MAX_SNAPSHOT_BYTES {
                        return;
                    }
                    let Some(file) = buffer_ref.file().and_then(|file| file.as_local()) else {
                        return;
                    };
                    (file.abs_path(cx), buffer_ref.text())
                };
                let root = default_root();
                cx.background_spawn(async move {
                    record_snapshot(&root, &abs_path, &text).log_err();
                })
                .detach();
            })
            .detach();
        }
    };

    let existing_buffers: Vec<_> = buffer_store.read(cx).buffers().collect();
    for buffer in existing_buffers {
        attach_buffer(buffer, cx);
    }

    cx.subscribe(&buffer_store, move |_, _, event: &BufferStoreEvent, cx| {
        if let BufferStoreEvent::BufferAdded(buffer) = event {
            attach_buffer(buffer.clone(), cx);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_local_history_record_dedup_read_and_prune() {
        let root = std::env::temp_dir().join(format!(
            "zed-local-history-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let file = Path::new("/tmp/example/notes.md");

        // First save records snapshot 1.
        let first = record_snapshot_with_limit(&root, file, "v1\nline 2\n", 3)
            .expect("record v1")
            .expect("should create snapshot");
        assert_eq!(first.line_count, 2);

        // Identical save is deduplicated.
        let dup = record_snapshot_with_limit(&root, file, "v1\nline 2\n", 3).expect("dedup");
        assert!(dup.is_none());

        // Subsequent edits record distinct snapshots and prune oldest beyond max=3.
        let v2 = record_snapshot_with_limit(&root, file, "v2\n", 3)
            .unwrap()
            .unwrap();
        let v3 = record_snapshot_with_limit(&root, file, "v3\n", 3)
            .unwrap()
            .unwrap();
        let v4 = record_snapshot_with_limit(&root, file, "v4\n", 3)
            .unwrap()
            .unwrap();

        let listed = list_snapshots(&root, file).expect("list snapshots");
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].id, v4.id);
        assert_eq!(listed[1].id, v3.id);
        assert_eq!(listed[2].id, v2.id);

        assert_eq!(read_snapshot(&root, file, &v4.id).unwrap(), "v4\n");
        assert_eq!(read_snapshot(&root, file, &v2.id).unwrap(), "v2\n");
        assert!(read_snapshot(&root, file, &first.id).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
