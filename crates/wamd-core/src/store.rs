//! The history database: one row per scan, the folder totals that explain growth later, the
//! largest files, space per category, free-space samples, the cleanup log and sent notices.
//!
//! Only folders of at least [`SNAPSHOT_MIN_FOLDER`] (plus the top two levels) are kept, so a
//! snapshot stays small. Nothing here leaves the PC.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::categories::category_totals;
use crate::scan::ScanTree;
use crate::util::{data_dir, now_unix, path_key};

pub const SNAPSHOT_MIN_FOLDER: u64 = 32 << 20;
pub const SNAPSHOT_KEEP_DEPTH: u32 = 2;
const SNAPSHOT_TOP_FILES: usize = 300;

pub type Result<T> = rusqlite::Result<T>;

pub struct Store {
    conn: Connection,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRow {
    pub id: i64,
    pub drive: String,
    pub started: i64,
    pub finished: i64,
    pub total: u64,
    pub free: u64,
    pub scanned: u64,
    pub files: u64,
    pub denied: u64,
    pub elevated: bool,
    pub source: String,
}

impl ScanRow {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupRecord {
    pub id: i64,
    pub at: i64,
    pub item: String,
    pub label: String,
    /// "recycle", "delete", "windows" (an official Windows tool) or "app" (the app's own method)
    pub method: String,
    pub freed: u64,
    pub files: u64,
    pub failed: u64,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub at: i64,
    pub total: u64,
    pub free: u64,
}

impl Store {
    pub fn open() -> Result<Store> {
        Self::open_at(&data_dir().join("history.db"))
    }

    pub fn open_at(path: &Path) -> Result<Store> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS scans(
                id INTEGER PRIMARY KEY, drive TEXT NOT NULL, started INTEGER NOT NULL, finished INTEGER NOT NULL,
                total INTEGER NOT NULL, free INTEGER NOT NULL, scanned INTEGER NOT NULL, files INTEGER NOT NULL,
                denied INTEGER NOT NULL, elevated INTEGER NOT NULL, source TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS scans_drive ON scans(drive, finished);
             CREATE TABLE IF NOT EXISTS folders(
                scan_id INTEGER NOT NULL REFERENCES scans(id) ON DELETE CASCADE, path TEXT NOT NULL,
                alloc INTEGER NOT NULL, files INTEGER NOT NULL, PRIMARY KEY(scan_id, path)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS top_files(
                scan_id INTEGER NOT NULL REFERENCES scans(id) ON DELETE CASCADE, path TEXT NOT NULL,
                alloc INTEGER NOT NULL, modified INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS top_files_scan ON top_files(scan_id);
             CREATE TABLE IF NOT EXISTS categories(
                scan_id INTEGER NOT NULL REFERENCES scans(id) ON DELETE CASCADE, category TEXT NOT NULL,
                alloc INTEGER NOT NULL, PRIMARY KEY(scan_id, category)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS samples(
                drive TEXT NOT NULL, at INTEGER NOT NULL, total INTEGER NOT NULL, free INTEGER NOT NULL,
                PRIMARY KEY(drive, at)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS cleanups(
                id INTEGER PRIMARY KEY, at INTEGER NOT NULL, item TEXT NOT NULL, label TEXT NOT NULL,
                method TEXT NOT NULL, freed INTEGER NOT NULL, files INTEGER NOT NULL, failed INTEGER NOT NULL,
                detail TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS notices(
                id INTEGER PRIMARY KEY, at INTEGER NOT NULL, kind TEXT NOT NULL, drive TEXT NOT NULL,
                title TEXT NOT NULL, body TEXT NOT NULL);",
        )?;
        Ok(Store { conn })
    }

    /// Saves a finished scan of `drive` ("C:") and returns its id.
    pub fn save_scan(
        &mut self,
        drive: &str,
        total: u64,
        free: u64,
        tree: &ScanTree,
        source: &str,
        elevated: bool,
    ) -> Result<i64> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO scans(drive, started, finished, total, free, scanned, files, denied, elevated, source)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                drive,
                tree.started,
                tree.finished,
                total as i64,
                free as i64,
                tree.total_alloc() as i64,
                tree.total_files() as i64,
                tree.denied_dirs() as i64,
                elevated,
                source
            ],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut ins = tx.prepare("INSERT OR REPLACE INTO folders(scan_id, path, alloc, files) VALUES(?1, ?2, ?3, ?4)")?;
            let root_depth = tree.root.trim_end_matches('\\').matches('\\').count();
            for (path, alloc, files) in tree.folders() {
                let depth = path.trim_end_matches('\\').matches('\\').count().saturating_sub(root_depth) as u32;
                if depth <= SNAPSHOT_KEEP_DEPTH || alloc >= SNAPSHOT_MIN_FOLDER {
                    ins.execute(params![id, path, alloc as i64, files as i64])?;
                }
            }
            let mut ins = tx.prepare("INSERT INTO top_files(scan_id, path, alloc, modified) VALUES(?1, ?2, ?3, ?4)")?;
            for (path, item) in tree.top_files.iter().take(SNAPSHOT_TOP_FILES) {
                ins.execute(params![id, path, item.alloc as i64, item.modified])?;
            }
            let mut ins = tx.prepare("INSERT OR REPLACE INTO categories(scan_id, category, alloc) VALUES(?1, ?2, ?3)")?;
            for (cat, alloc) in category_totals(tree) {
                ins.execute(params![id, cat, alloc as i64])?;
            }
        }
        tx.commit()?;
        self.add_sample(drive, total, free)?;
        Ok(id)
    }

    fn row(r: &rusqlite::Row) -> Result<ScanRow> {
        Ok(ScanRow {
            id: r.get(0)?,
            drive: r.get(1)?,
            started: r.get(2)?,
            finished: r.get(3)?,
            total: r.get::<_, i64>(4)? as u64,
            free: r.get::<_, i64>(5)? as u64,
            scanned: r.get::<_, i64>(6)? as u64,
            files: r.get::<_, i64>(7)? as u64,
            denied: r.get::<_, i64>(8)? as u64,
            elevated: r.get(9)?,
            source: r.get(10)?,
        })
    }

    /// Scans of a drive, newest first.
    pub fn scans(&self, drive: &str, limit: usize) -> Result<Vec<ScanRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, drive, started, finished, total, free, scanned, files, denied, elevated, source
             FROM scans WHERE drive = ?1 ORDER BY finished DESC LIMIT ?2",
        )?;
        st.query_map(params![drive, limit as i64], Self::row)?.collect()
    }

    pub fn scan(&self, id: i64) -> Result<Option<ScanRow>> {
        self.conn
            .query_row(
                "SELECT id, drive, started, finished, total, free, scanned, files, denied, elevated, source
                 FROM scans WHERE id = ?1",
                params![id],
                Self::row,
            )
            .optional()
    }

    pub fn last_scan_time(&self) -> Result<Option<i64>> {
        self.conn.query_row("SELECT MAX(finished) FROM scans", [], |r| r.get(0))
    }

    /// Folder totals of a scan, keyed by [`path_key`].
    pub fn folders(&self, scan_id: i64) -> Result<HashMap<String, (String, u64, u64)>> {
        let mut st = self.conn.prepare("SELECT path, alloc, files FROM folders WHERE scan_id = ?1")?;
        let rows = st.query_map(params![scan_id], |r| {
            let path: String = r.get(0)?;
            Ok((path_key(&path), (path, r.get::<_, i64>(1)? as u64, r.get::<_, i64>(2)? as u64)))
        })?;
        rows.collect()
    }

    pub fn top_files(&self, scan_id: i64) -> Result<Vec<(String, u64, i64)>> {
        let mut st =
            self.conn.prepare("SELECT path, alloc, modified FROM top_files WHERE scan_id = ?1 ORDER BY alloc DESC")?;
        st.query_map(params![scan_id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64, r.get(2)?)))?.collect()
    }

    pub fn categories(&self, scan_id: i64) -> Result<Vec<(String, u64)>> {
        let mut st =
            self.conn.prepare("SELECT category, alloc FROM categories WHERE scan_id = ?1 ORDER BY alloc DESC")?;
        st.query_map(params![scan_id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?.collect()
    }

    /// Records free space; at most one sample per drive per hour.
    pub fn add_sample(&self, drive: &str, total: u64, free: u64) -> Result<()> {
        let at = now_unix();
        let last: Option<i64> =
            self.conn.query_row("SELECT MAX(at) FROM samples WHERE drive = ?1", params![drive], |r| r.get(0))?;
        if last.is_some_and(|l| at - l < 3600) {
            return Ok(());
        }
        self.conn.execute(
            "INSERT OR REPLACE INTO samples(drive, at, total, free) VALUES(?1, ?2, ?3, ?4)",
            params![drive, at, total as i64, free as i64],
        )?;
        Ok(())
    }

    /// Free-space samples since `since`, oldest first.
    pub fn samples(&self, drive: &str, since: i64) -> Result<Vec<Sample>> {
        let mut st =
            self.conn.prepare("SELECT at, total, free FROM samples WHERE drive = ?1 AND at >= ?2 ORDER BY at")?;
        st.query_map(params![drive, since], |r| {
            Ok(Sample { at: r.get(0)?, total: r.get::<_, i64>(1)? as u64, free: r.get::<_, i64>(2)? as u64 })
        })?
        .collect()
    }

    pub fn log_cleanup(&self, rec: &CleanupRecord) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO cleanups(at, item, label, method, freed, files, failed, detail)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                rec.at,
                rec.item,
                rec.label,
                rec.method,
                rec.freed as i64,
                rec.files as i64,
                rec.failed as i64,
                rec.detail
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn cleanups(&self, limit: usize) -> Result<Vec<CleanupRecord>> {
        let mut st = self.conn.prepare(
            "SELECT id, at, item, label, method, freed, files, failed, detail FROM cleanups ORDER BY at DESC, id DESC LIMIT ?1",
        )?;
        st.query_map(params![limit as i64], |r| {
            Ok(CleanupRecord {
                id: r.get(0)?,
                at: r.get(1)?,
                item: r.get(2)?,
                label: r.get(3)?,
                method: r.get(4)?,
                freed: r.get::<_, i64>(5)? as u64,
                files: r.get::<_, i64>(6)? as u64,
                failed: r.get::<_, i64>(7)? as u64,
                detail: r.get(8)?,
            })
        })?
        .collect()
    }

    /// When the last cleanup with this method (for example "auto") happened.
    pub fn last_cleanup(&self, method: &str) -> Result<Option<i64>> {
        self.conn.query_row("SELECT MAX(at) FROM cleanups WHERE method = ?1", params![method], |r| r.get(0))
    }

    pub fn add_notice(&self, kind: &str, drive: &str, title: &str, body: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO notices(at, kind, drive, title, body) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![now_unix(), kind, drive, title, body],
        )?;
        Ok(())
    }

    /// When a notice of this kind was last sent for this drive.
    pub fn last_notice(&self, kind: &str, drive: &str) -> Result<Option<i64>> {
        self.conn.query_row(
            "SELECT MAX(at) FROM notices WHERE kind = ?1 AND drive = ?2",
            params![kind, drive],
            |r| r.get(0),
        )
    }

    pub fn last_any_notice(&self) -> Result<Option<i64>> {
        self.conn.query_row("SELECT MAX(at) FROM notices", [], |r| r.get(0))
    }

    /// Keeps every scan of the last 31 days, then the newest scan of each week for a year.
    pub fn prune(&self) -> Result<()> {
        let now = now_unix();
        let month = now - 31 * 86_400;
        let year = now - 366 * 86_400;
        self.conn.execute("DELETE FROM scans WHERE finished < ?1", params![year])?;
        self.conn.execute(
            "DELETE FROM scans WHERE finished < ?1 AND id NOT IN (
                SELECT MAX(id) FROM scans WHERE finished < ?1 GROUP BY drive, finished / 604800)",
            params![month],
        )?;
        self.conn.execute("DELETE FROM samples WHERE at < ?1", params![year])?;
        self.conn.execute("DELETE FROM notices WHERE at < ?1", params![year])?;
        Ok(())
    }

    /// Deletes all history (scans, samples, notices). The cleanup log is kept.
    pub fn forget_history(&self) -> Result<()> {
        self.conn.execute_batch("DELETE FROM scans; DELETE FROM samples; DELETE FROM notices; VACUUM;")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Progress, ScanOptions, scan};

    #[test]
    fn saves_and_reads_a_scan() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("f.bin"), vec![0u8; 10_000]).unwrap();
        let tree = scan(&data, &ScanOptions::interactive(), &Progress::default());
        let mut store = Store::open_at(&dir.path().join("h.db")).unwrap();
        let id = store.save_scan("T:", 1000, 400, &tree, "test", false).unwrap();
        let scans = store.scans("T:", 10).unwrap();
        assert_eq!(scans.len(), 1);
        assert_eq!(scans[0].id, id);
        assert_eq!(scans[0].used(), 600);
        assert!(!store.folders(id).unwrap().is_empty());
        assert_eq!(store.top_files(id).unwrap().len(), 1);
        store.prune().unwrap();
        assert_eq!(store.scans("T:", 10).unwrap().len(), 1);
    }
}
