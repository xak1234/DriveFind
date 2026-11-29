use super::{
    catalog::{self, Roots},
    search,
};
use rusqlite::{params, Connection};
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

type TestResult = catalog::Result<()>;
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Fixture {
    db: Connection,
    disk: PathBuf,
    cache: PathBuf,
    _temp: Temp,
}
impl Fixture {
    fn new() -> catalog::Result<Self> {
        let parent = std::env::temp_dir().join(format!(
            "drivefind-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&parent)?;
        let temp = Temp(parent.clone());
        let disk = parent.join("disk");
        let cache = parent.join("cache");
        fs::create_dir(&disk)?;
        fs::create_dir(&cache)?;
        let mut db = catalog::open_writer(&cache.join("index.sqlite3"))?;
        let root = disk.to_string_lossy().into_owned();
        let tx = db.transaction()?;
        catalog::set_selection(&tx, &Roots::from([root.clone()]))?;
        catalog::mount(&tx, &root, 71)?;
        tx.commit()?;
        Ok(Self {
            db,
            disk,
            cache,
            _temp: temp,
        })
    }
    fn scan(&mut self, start: &Path, deep: bool) -> TestResult {
        let mut queue = VecDeque::from([(start.to_owned(), deep)]);
        let tx = self.db.transaction()?;
        while let Some((p, deep)) = queue.pop_front() {
            let delta = catalog::scan_directory(&tx, &p, deep, &self.cache)?;
            queue.extend(delta.children.into_iter().map(|c| (c, true)));
        }
        tx.commit()?;
        Ok(())
    }
    fn all(&mut self) -> TestResult {
        self.scan(&self.disk.clone(), true)
    }
    fn paths(&self, q: &str) -> catalog::Result<Vec<PathBuf>> {
        Ok(search::find(&self.db, q, search::EntryFilter::All)?
            .hits
            .into_iter()
            .map(|h| h.path())
            .collect())
    }
}

#[test]
fn finds_filename_and_folder_without_reading_contents() -> TestResult {
    let mut f = Fixture::new()?;
    let dir = f.disk.join("Accounts");
    fs::create_dir(&dir)?;
    let file = dir.join("Invoice-April.pdf");
    fs::write(&file, b"private contents phrase")?;
    f.all()?;
    assert_eq!(f.paths("VOICE-ap")?, std::slice::from_ref(&file));
    assert_eq!(f.paths("accounts/april")?, std::slice::from_ref(&file));
    assert_eq!(f.paths(r"Accounts\")?, [file]);
    assert_eq!(f.paths("accounts")?, [dir]);
    assert!(f.paths("private contents")?.is_empty());
    assert_eq!(catalog::total(&f.db)?, 2);
    Ok(())
}

#[test]
fn unicode_short_queries_and_literal_brackets() -> TestResult {
    let mut f = Fixture::new()?;
    let file = f.disk.join("Über-Budget[7]_50%.txt");
    fs::write(&file, b"")?;
    f.all()?;
    for q in ["ÜBER", "ü", "_", "%", "[7]", "get[7]", "50%", "TXT"] {
        assert_eq!(f.paths(q)?, std::slice::from_ref(&file));
    }
    for q in ["*", "?", "get[8]", "unrelated"] {
        assert!(f.paths(q)?.is_empty());
    }
    use std::os::windows::ffi::OsStringExt;
    let unusual = std::ffi::OsString::from_wide(&[0x78, 0xd800, 0x7a]);
    assert_eq!(catalog::decode(&catalog::encode(&unusual)), unusual);
    Ok(())
}

#[test]
fn reconciles_renamed_and_removed_subtrees() -> TestResult {
    let mut f = Fixture::new()?;
    let old = f.disk.join("Old");
    let new = f.disk.join("New");
    fs::create_dir_all(old.join("Nested"))?;
    fs::write(old.join("Nested").join("Memo.txt"), b"")?;
    f.all()?;
    fs::rename(&old, &new)?;
    f.scan(&f.disk.clone(), false)?;
    assert!(f.paths(r"old\memo")?.is_empty());
    assert_eq!(f.paths(r"new\memo")?, [new.join("Nested").join("Memo.txt")]);
    fs::remove_dir_all(&new)?;
    f.scan(&f.disk.clone(), false)?;
    assert!(f.paths("memo")?.is_empty());
    assert_eq!(catalog::total(&f.db)?, 0);
    Ok(())
}

#[test]
fn incomplete_directory_read_preserves_previous_entries() -> TestResult {
    let mut f = Fixture::new()?;
    let dir = f.disk.join("Archived");
    fs::create_dir(&dir)?;
    fs::write(dir.join("Keep.txt"), b"")?;
    f.all()?;
    fs::rename(&dir, f.disk.join("Unavailable"))?;
    let tx = f.db.transaction()?;
    assert_eq!(
        catalog::scan_directory(&tx, &dir, true, &f.cache)?.skipped,
        1
    );
    tx.commit()?;
    assert_eq!(f.paths("keep")?, [dir.join("Keep.txt")]);
    Ok(())
}

#[test]
fn deselection_and_volume_swap_hide_old_results() -> TestResult {
    let mut f = Fixture::new()?;
    let root = f.disk.to_string_lossy().into_owned();
    fs::write(f.disk.join("on-stick.txt"), b"")?;
    f.all()?;
    let tx = f.db.transaction()?;
    catalog::set_selection(&tx, &Roots::new())?;
    tx.commit()?;
    assert!(f.paths("stick")?.is_empty());
    assert!(catalog::selected(&search::reader(&f.cache.join("index.sqlite3"))?)?.is_empty());
    let tx = f.db.transaction()?;
    catalog::set_selection(&tx, &Roots::from([root.clone()]))?;
    catalog::mount(&tx, &root, 72)?;
    tx.commit()?;
    assert!(f.paths("stick")?.is_empty());
    assert_eq!(catalog::total(&f.db)?, 0);
    Ok(())
}

#[test]
fn read_connection_sees_only_committed_updates() -> TestResult {
    let mut f = Fixture::new()?;
    let read = search::reader(&f.cache.join("index.sqlite3"))?;
    fs::write(f.disk.join("Committed.txt"), b"")?;
    let tx = f.db.transaction()?;
    catalog::scan_directory(&tx, &f.disk, true, &f.cache)?;
    assert!(search::find(&read, "commit", search::EntryFilter::All)?
        .hits
        .is_empty());
    tx.commit()?;
    assert_eq!(
        search::find(&read, "commit", search::EntryFilter::All)?
            .hits
            .len(),
        1
    );
    Ok(())
}

#[test]
fn repeated_scans_keep_counts_and_rank_exact_name_first() -> TestResult {
    let mut f = Fixture::new()?;
    for i in 0..270 {
        fs::write(f.disk.join(format!("also-needle-{i}.txt")), b"")?;
    }
    let exact = f.disk.join("needle");
    fs::write(&exact, b"")?;
    f.all()?;
    f.all()?;
    let result = search::find(&f.db, "NEEDLE", search::EntryFilter::All)?;
    assert!(result.more);
    assert_eq!(result.hits.len(), search::LIMIT);
    assert_eq!(result.hits[0].path(), exact);
    assert_eq!(catalog::total(&f.db)?, 271);
    Ok(())
}

#[test]
fn junction_loops_are_listed_once() -> TestResult {
    use std::process::Command;
    let mut f = Fixture::new()?;
    fs::create_dir(f.disk.join("Child"))?;
    let link = f.disk.join("Child").join("Cycle");
    let out = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&link)
        .arg(&f.disk)
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    f.all()?;
    assert!(search::find(&f.db, "cycle", search::EntryFilter::Files)?
        .hits
        .is_empty());
    let folders = search::find(&f.db, "cycle", search::EntryFilter::Folders)?;
    assert_eq!(folders.hits[0].path(), link);
    assert!(folders.hits[0].is_folder);
    assert_eq!(f.paths("cycle")?, [link]);
    assert_eq!(catalog::total(&f.db)?, 2);
    Ok(())
}

#[test]
fn catches_up_after_restart_and_preserves_selection() -> TestResult {
    let mut f = Fixture::new()?;
    let old = f.disk.join("Before.txt");
    let new = f.disk.join("After.txt");
    fs::write(&old, b"")?;
    f.all()?;
    let db_file = f.cache.join("index.sqlite3");
    let saved = std::mem::replace(&mut f.db, Connection::open_in_memory()?);
    drop(saved);
    fs::rename(&old, &new)?;
    f.db = catalog::open_writer(&db_file)?;
    assert_eq!(
        catalog::selected(&f.db)?,
        Roots::from([f.disk.to_string_lossy().into_owned()])
    );
    f.all()?;
    assert!(f.paths("before")?.is_empty());
    assert_eq!(f.paths("after")?, [new]);
    Ok(())
}

#[test]
#[ignore = "release timing run over one million generated catalogue records"]
fn benchmark_indexed_queries() -> TestResult {
    let mut f = Fixture::new()?;
    let root = f.disk.to_string_lossy().into_owned();
    let parent: i64 = f.db.query_row("SELECT id FROM folders", [], |r| r.get(0))?;
    let mut dirs = Vec::new();
    let tx = f.db.transaction()?;
    for i in 0..1000 {
        let p = f.disk.join(format!("Group-{i:03}"));
        tx.execute(
            "INSERT INTO folders(root,parent,raw,folded) VALUES(?1,?2,?3,?4)",
            params![
                root,
                parent,
                catalog::encode(p.as_os_str()),
                p.to_string_lossy().to_lowercase()
            ],
        )?;
        dirs.push(tx.last_insert_rowid());
    }
    tx.commit()?;
    let mut queries = Vec::new();
    for batch in 0..100 {
        let tx = f.db.transaction()?;
        {
            let mut insert =
                tx.prepare("INSERT INTO entries(folder,raw,folded,kind) VALUES(?1,?2,?3,0)")?;
            for pos in 0..10_000u32 {
                let idx = batch * 10_000 + pos;
                let id = format!("{:08x}", idx.wrapping_mul(2654435761));
                let name = format!("asset-{id}.bin");
                insert.execute(params![
                    dirs[idx as usize % dirs.len()],
                    catalog::encode(OsStr::new(&name)),
                    name
                ])?;
                if pos == 7927 {
                    queries.push(id);
                }
            }
        }
        tx.commit()?;
    }
    let reader = search::reader(&f.cache.join("index.sqlite3"))?;
    let mut times = Vec::new();
    for q in queries {
        let t = Instant::now();
        assert_eq!(
            search::find(&reader, &q, search::EntryFilter::All)?
                .hits
                .len(),
            1
        );
        times.push(t.elapsed().as_micros());
    }
    times.sort_unstable();
    println!(
        "1,000,000 entries; 100 distinct substring searches; median {} us; p95 {} us; max {} us",
        times[49], times[94], times[99]
    );
    Ok(())
}

#[test]
fn selected_drives_can_share_a_filename() -> TestResult {
    let mut f = Fixture::new()?;
    let other = f.disk.with_file_name("second-disk");
    fs::create_dir(&other)?;
    let primary = f.disk.to_string_lossy().into_owned();
    let secondary = other.to_string_lossy().into_owned();
    let tx = f.db.transaction()?;
    catalog::set_selection(&tx, &Roots::from([primary.clone(), secondary.clone()]))?;
    catalog::mount(&tx, &secondary, 89)?;
    tx.commit()?;
    fs::write(f.disk.join("Map.txt"), b"")?;
    fs::write(other.join("Map.txt"), b"")?;
    f.all()?;
    f.scan(&other, true)?;
    assert_eq!(f.paths("map")?.len(), 2);
    let tx = f.db.transaction()?;
    catalog::set_selection(&tx, &Roots::from([primary]))?;
    tx.commit()?;
    assert_eq!(f.paths("map")?, [f.disk.join("Map.txt")]);
    Ok(())
}

#[test]
fn filters_files_and_folders_before_limiting_results() -> TestResult {
    use search::EntryFilter::{All, Files, Folders, None};
    let mut f = Fixture::new()?;
    let container = f.disk.join("Accounts");
    fs::create_dir(&container)?;
    for i in 0..260 {
        fs::write(container.join(format!("Invoice-{i}.pdf")), b"")?;
    }
    let dir = container.join("Invoice");
    fs::create_dir(&dir)?;
    f.all()?;
    let only_folders = search::find(&f.db, "accounts/invoi", Folders)?;
    assert!(!only_folders.more);
    assert_eq!(only_folders.hits.len(), 1);
    assert!(only_folders.hits[0].is_folder);
    assert_eq!(only_folders.hits[0].path(), dir);
    let only_files = search::find(&f.db, "invoice", Files)?;
    assert!(only_files.more);
    assert!(only_files.hits.iter().all(|h| !h.is_folder));
    assert_eq!(only_files.hits.len(), search::LIMIT);
    assert!(only_files
        .hits
        .iter()
        .all(|h| h.name.to_string_lossy().ends_with(".pdf")));
    let exact = search::find(&f.db, "invoice", All)?;
    assert_eq!(exact.hits[0].path(), dir);
    assert!(search::find(&f.db, "invoice", None)?.hits.is_empty());
    assert_eq!(search::find(&f.db, r"accounts\", Folders)?.hits.len(), 1);
    Ok(())
}
