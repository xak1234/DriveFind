//! The reader has its own SQLite connection. All user text is bound literally.
use crate::catalog::{decode, Result};
use rusqlite::{params_from_iter, Connection, OpenFlags};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const LIMIT: usize = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryFilter {
    All,
    Files,
    Folders,
    None,
}
impl EntryFilter {
    pub fn from_checks(files: bool, folders: bool) -> Self {
        match (files, folders) {
            (true, true) => Self::All,
            (true, false) => Self::Files,
            (false, true) => Self::Folders,
            (false, false) => Self::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub name: OsString,
    pub folder: PathBuf,
    pub is_folder: bool,
}
impl Hit {
    pub fn path(&self) -> PathBuf {
        self.folder.join(&self.name)
    }
}

pub fn reader(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch("PRAGMA cache_size=-8192; PRAGMA query_only=ON;")?;
    Ok(db)
}

fn glob_literal(text: &str) -> String {
    let mut pattern = String::from("*");
    for ch in text.chars() {
        match ch {
            '*' => pattern.push_str("[*]"),
            '?' => pattern.push_str("[?]"),
            '[' => pattern.push_str("[[]"),
            _ => pattern.push(ch),
        }
    }
    pattern.push('*');
    pattern
}

fn lookup(
    db: &Connection,
    folder: &str,
    name: &str,
    exact: bool,
    filter: EntryFilter,
    limit: usize,
) -> rusqlite::Result<Vec<Hit>> {
    let mut query = String::from("SELECT i.raw,d.raw,i.kind IN (1,2) FROM entries i JOIN folders d ON d.id=i.folder JOIN roots r ON r.root=d.root ");
    let indexed_name = !exact && name.chars().count() >= 3;
    if indexed_name {
        query.push_str("JOIN name_terms n ON n.rowid=i.id ");
    }
    query.push_str("WHERE r.enabled=1 AND r.online=1 ");
    // These are the existing catalogue kinds, including file and directory reparse points.
    match filter {
        EntryFilter::Files => query.push_str("AND i.kind IN (0,3) "),
        EntryFilter::Folders => query.push_str("AND i.kind IN (1,2) "),
        EntryFilter::All => {}
        EntryFilter::None => return Ok(Vec::new()),
    }
    let mut args = Vec::new();
    if !name.is_empty() {
        if exact {
            query.push_str("AND i.folded=? ");
            args.push(name.to_owned());
        } else {
            if indexed_name {
                query.push_str("AND n.folded GLOB ? ");
                args.push(glob_literal(name));
            } else {
                query.push_str("AND instr(i.folded,?)>0 ");
                args.push(name.to_owned());
            }
            query.push_str("AND i.folded<>? ");
            args.push(name.to_owned());
        }
    }
    if !folder.is_empty() {
        if folder.chars().count() >= 3 {
            query.push_str("AND d.id IN (SELECT rowid FROM folder_terms WHERE folded GLOB ?) ");
            args.push(glob_literal(folder));
        } else {
            query.push_str("AND instr(d.folded,?)>0 ");
            args.push(folder.to_owned());
        }
    }
    query.push_str(&format!("LIMIT {limit}"));
    let mut stmt = db.prepare_cached(&query)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), |r| {
        let name: Vec<u8> = r.get(0)?;
        let folder: Vec<u8> = r.get(1)?;
        Ok(Hit {
            name: decode(&name),
            folder: PathBuf::from(decode(&folder)),
            is_folder: r.get(2)?,
        })
    })?;
    rows.collect()
}

#[derive(Default)]
pub struct Matches {
    pub hits: Vec<Hit>,
    pub more: bool,
}

pub fn find(db: &Connection, input: &str, filter: EntryFilter) -> rusqlite::Result<Matches> {
    let query = input.trim().replace('/', "\\").to_lowercase();
    if query.is_empty() || filter == EntryFilter::None {
        return Ok(Matches::default());
    }
    let (folder, name) = query.rsplit_once('\\').unwrap_or(("", &query));
    if name.is_empty() && folder.is_empty() {
        return Ok(Matches::default());
    }
    let mut hits = if name.is_empty() {
        Vec::new()
    } else {
        lookup(db, folder, name, true, filter, LIMIT + 1)?
    };
    if hits.len() <= LIMIT {
        hits.extend(lookup(
            db,
            folder,
            name,
            false,
            filter,
            LIMIT + 1 - hits.len(),
        )?);
    }
    let more = hits.len() > LIMIT;
    hits.truncate(LIMIT);
    hits.sort_by_cached_key(|h| {
        let n = h.name.to_string_lossy().to_lowercase();
        (n != name, !n.starts_with(name), n, h.folder.clone())
    });
    Ok(Matches { hits, more })
}
