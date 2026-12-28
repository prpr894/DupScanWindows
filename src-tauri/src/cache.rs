use crate::{
    media::Fingerprint,
    model::{Control, FileItem},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Cached {
    pub identity: String,
    pub partial: Option<[u8; 32]>,
    pub full: Option<[u8; 32]>,
    pub media: Option<Fingerprint>,
}

pub(crate) struct SaveRecord {
    pub path: String,
    pub size: u64,
    pub mtime: u64,
    pub cached: Cached,
}

pub(crate) struct Cache(Connection);
impl Cache {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_millis(1000))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA cache_size=-16384;
            PRAGMA mmap_size=67108864;
            PRAGMA temp_store=MEMORY;
            CREATE TABLE IF NOT EXISTS fingerprints_v1(
                path TEXT PRIMARY KEY, size INTEGER NOT NULL, mtime INTEGER NOT NULL,
                identity TEXT NOT NULL, partial_hash BLOB, full_hash BLOB,
                media_fingerprint TEXT, media_blob BLOB
            ) WITHOUT ROWID;",
        )?;
        // Seamless migration for existing v1 SQLite caches lacking media_blob.
        let has_blob: bool = {
            let mut stmt = db.prepare("PRAGMA table_info(fingerprints_v1)")?;
            let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for name in names {
                if name?.eq_ignore_ascii_case("media_blob") {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_blob {
            db.execute("ALTER TABLE fingerprints_v1 ADD COLUMN media_blob BLOB", [])?;
        }
        Ok(Self(db))
    }

    pub fn lookup_batch(
        &self,
        files: impl ExactSizeIterator<Item = FileItem>,
        control: &Control,
    ) -> Result<rusqlite::Result<Vec<Cached>>, String> {
        // Hold one deferred read transaction across the batch to avoid per-row WAL snapshot churn.
        let tx = match self.0.unchecked_transaction() {
            Ok(tx) => tx,
            Err(e) => return Ok(Err(e)),
        };
        let mut results = Vec::with_capacity(files.len());
        let outcome = (|| -> Result<rusqlite::Result<()>, String> {
            let mut stmt = match tx.prepare_cached(
                "SELECT identity,partial_hash,full_hash,media_fingerprint,media_blob
                FROM fingerprints_v1 WHERE path=? AND size=? AND mtime=?",
            ) {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            for (i, file) in files.enumerate() {
                if i & 1023 == 0 {
                    control.check()?;
                }
                let found = stmt
                    .query_row(
                        params![file.path, file.size as i64, file.stamp.mtime as i64],
                        |r| {
                            let encoded: Option<String> = r.get(3)?;
                            let blob: Option<Vec<u8>> = r.get(4)?;
                            let media = blob
                                .as_deref()
                                .and_then(Fingerprint::from_bytes)
                                .or_else(|| {
                                    encoded
                                        .and_then(|s| serde_json::from_str::<Fingerprint>(&s).ok())
                                })
                                .filter(|fp| fp.matches(file.kind));
                            Ok(Cached {
                                identity: r.get(0)?,
                                partial: r.get(1)?,
                                full: r.get(2)?,
                                media,
                            })
                        },
                    )
                    .optional();
                match found {
                    Ok(c) => results.push(c.unwrap_or_default()),
                    Err(e) => return Ok(Err(e)),
                }
            }
            Ok(Ok(()))
        })()?;
        drop(tx);
        match outcome {
            Ok(()) => Ok(Ok(results)),
            Err(e) => Ok(Err(e)),
        }
    }

    pub fn save_records(&mut self, values: &[SaveRecord]) -> rusqlite::Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO fingerprints_v1
                (path,size,mtime,identity,partial_hash,full_hash,media_fingerprint,media_blob)
                VALUES(?,?,?,?,?,?,NULL,?)",
            )?;
            for r in values {
                let blob = r.cached.media.as_ref().map(Fingerprint::to_bytes);
                stmt.execute(params![
                    r.path,
                    r.size as i64,
                    r.mtime as i64,
                    r.cached.identity,
                    r.cached.partial,
                    r.cached.full,
                    blob
                ])?;
            }
        }
        tx.commit()
    }
}

pub(crate) struct CacheWriter {
    tx: Option<SyncSender<Vec<SaveRecord>>>,
    handle: Option<JoinHandle<Option<rusqlite::Error>>>,
}
impl CacheWriter {
    pub fn start(mut db: Cache) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Vec<SaveRecord>>(16);
        let handle = thread::Builder::new()
            .name("dupscan-db".into())
            .spawn(move || {
                let mut error = None;
                let mut buffer: Vec<SaveRecord> = Vec::with_capacity(512);
                while let Ok(first) = rx.recv() {
                    if error.is_some() {
                        continue;
                    }
                    buffer.extend(first);
                    while buffer.len() < 2048 {
                        match rx.try_recv() {
                            Ok(more) => buffer.extend(more),
                            Err(_) => break,
                        }
                    }
                    // Sorting by WITHOUT ROWID primary key reduces B-tree page splits.
                    buffer.sort_unstable_by(|a, b| a.path.cmp(&b.path));
                    if let Err(e) = db.save_records(&buffer) {
                        error = Some(e);
                    }
                    buffer.clear();
                }
                error
            })
            .expect("spawn dupscan-db thread");
        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    pub fn send(&self, batch: Vec<SaveRecord>) {
        if batch.is_empty() {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(batch);
        }
    }

    pub fn finish(mut self) -> Option<rusqlite::Error> {
        drop(self.tx.take());
        self.handle.take().and_then(|h| h.join().ok().flatten())
    }
}
