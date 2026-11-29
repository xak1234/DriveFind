//! Persistent per-user catalogue. Folder paths are stored once, native names losslessly as UTF-16.
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub type Roots = BTreeSet<String>;

pub fn encode(s: &OsStr) -> Vec<u8> {
    s.encode_wide().flat_map(u16::to_le_bytes).collect()
}

pub fn decode(bytes: &[u8]) -> OsString {
    OsString::from_wide(
        &bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>(),
    )
}

pub fn open_writer(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
        PRAGMA foreign_keys=ON; PRAGMA cache_size=-12288; PRAGMA temp_store=MEMORY;",
    )?;
    let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    match version {
        0 => db.execute_batch(include_str!("schema.sql"))?,
        1 => {}
        v => return Err(format!("Unsupported index format {v} in {}", path.display()).into()),
    }
    Ok(db)
}

pub fn selected(db: &Connection) -> rusqlite::Result<Roots> {
    let mut sql = db.prepare("SELECT root FROM roots WHERE enabled=1")?;
    let rows = sql.query_map([], |r| r.get(0))?;
    rows.collect()
}

pub fn set_selection(tx: &Transaction<'_>, roots: &Roots) -> rusqlite::Result<()> {
    let previous = selected(tx)?;
    for s in previous.difference(roots) {
        tx.execute("UPDATE roots SET enabled=0, online=0 WHERE root=?1", [s])?;
    }
    for s in roots.difference(&previous) {
        tx.execute(
            "INSERT INTO roots(root,enabled) VALUES(?1,1)
            ON CONFLICT(root) DO UPDATE SET enabled=1",
            [s],
        )?;
    }
    Ok(())
}

/// A different disk at the same letter must never inherit the previous disk's results.
pub fn mount(tx: &Transaction<'_>, root: &str, serial: u32) -> rusqlite::Result<()> {
    let old: Option<u32> = tx.query_row("SELECT serial FROM roots WHERE root=?1", [root], |r| {
        r.get(0)
    })?;
    if old.is_some_and(|s| s != serial) {
        tx.execute(
            "DELETE FROM folders WHERE root=?1 AND parent IS NULL",
            [root],
        )?;
    }
    tx.execute(
        "UPDATE roots SET serial=?1, online=1 WHERE root=?2",
        params![serial, root],
    )?;
    let path = Path::new(root);
    tx.execute(
        "INSERT OR IGNORE INTO folders(root,raw,folded) VALUES(?1,?2,?3)",
        params![root, encode(path.as_os_str()), root.to_lowercase()],
    )?;
    Ok(())
}

pub fn total(db: &Connection) -> rusqlite::Result<u64> {
    db.query_row(
        "SELECT COALESCE(sum(items),0) FROM roots WHERE enabled=1 AND online=1",
        [],
        |r| r.get(0),
    )
}

pub fn nearest_folder(db: &Connection, path: &Path) -> rusqlite::Result<Option<PathBuf>> {
    let mut sql = db.prepare_cached("SELECT 1 FROM folders WHERE raw=?1")?;
    for parent in path.ancestors() {
        if sql.exists([encode(parent.as_os_str())])? {
            return Ok(Some(parent.to_owned()));
        }
    }
    Ok(None)
}

#[derive(Default)]
pub struct Scan {
    pub children: Vec<PathBuf>,
    pub changed: bool,
    pub skipped: usize,
}

pub fn scan_directory(
    tx: &Transaction<'_>,
    path: &Path,
    deep: bool,
    exclude: &Path,
) -> rusqlite::Result<Scan> {
    let mut result = Scan::default();
    let row: Option<(i64, String)> = tx
        .prepare_cached("SELECT id,root FROM folders WHERE raw=?1")?
        .query_row([encode(path.as_os_str())], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((folder, root)) = row else {
        return Ok(result);
    };
    // Recheck the directory itself. A queued directory may have become a junction since discovery.
    if !fs::symlink_metadata(path)
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 && m.is_dir())
    {
        result.skipped = 1;
        return Ok(result);
    }
    let Ok(iter) = fs::read_dir(path) else {
        result.skipped = 1;
        return Ok(result);
    };
    let mut prior: HashMap<Vec<u8>, i64> = tx
        .prepare_cached("SELECT raw,kind FROM entries WHERE folder=?1")?
        .query_map([folder], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut save = tx.prepare_cached(
        "INSERT INTO entries(folder,raw,folded,kind) VALUES(?1,?2,?3,?4)
        ON CONFLICT(folder,raw) DO UPDATE SET kind=excluded.kind",
    )?;
    let mut add_folder = tx.prepare_cached(
        "INSERT OR IGNORE INTO folders(root,parent,raw,folded)
        VALUES(?1,?2,?3,?4)",
    )?;
    let mut drop_folder = tx.prepare_cached("DELETE FROM folders WHERE raw=?1 AND parent=?2")?;
    let mut count = 0i64;
    for entry in iter {
        let Ok(entry) = entry else {
            result.skipped += 1;
            continue;
        };
        let child = entry.path();
        if child == exclude {
            continue;
        }
        let name = entry.file_name();
        let raw = encode(&name);
        let Ok(meta) = entry.metadata() else {
            result.skipped += 1;
            continue;
        };
        let attrs = meta.file_attributes();
        let directory = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
        let link = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        // 0 file, 1 traversable folder, 2 directory link, 3 file link.
        let kind = match (directory, link) {
            (false, false) => 0,
            (true, false) => 1,
            (true, true) => 2,
            (false, true) => 3,
        };
        let old = prior.remove(&raw);
        count += 1;
        if old != Some(kind) {
            save.execute(params![
                folder,
                raw,
                name.to_string_lossy().to_lowercase(),
                kind
            ])?;
            if old == Some(1) {
                drop_folder.execute(params![encode(child.as_os_str()), folder])?;
            }
            if kind == 1 {
                add_folder.execute(params![
                    root,
                    folder,
                    encode(child.as_os_str()),
                    child.to_string_lossy().to_lowercase()
                ])?;
            }
            result.changed = true;
        }
        if kind == 1 && (deep || old != Some(kind)) {
            result.children.push(child);
        }
    }
    // A failed read is not evidence of a deletion.
    if result.skipped == 0 {
        let mut remove = tx.prepare_cached("DELETE FROM entries WHERE folder=?1 AND raw=?2")?;
        for (raw, kind) in prior {
            if kind == 1 {
                drop_folder
                    .execute(params![encode(path.join(decode(&raw)).as_os_str()), folder])?;
            }
            remove.execute(params![folder, raw])?;
            result.changed = true;
        }
    } else {
        count += prior.len() as i64;
    }
    if result.changed {
        tx.execute(
            "UPDATE folders SET items=?1 WHERE id=?2 AND items<>?1",
            params![count, folder],
        )?;
    }
    Ok(result)
}
