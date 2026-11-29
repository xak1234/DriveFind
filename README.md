# DriveFind

DriveFind is a small Windows x64 file finder written in Rust. Choose the drives to index, then type part of a name to find files and folders. Its dark search window opens from the system tray, and the index stays on your PC.

**[Download DriveFind 1.1.0 for Windows x64](https://github.com/xak1234/DriveFind/releases/download/v1.1.0/DriveFind-1.1.0-Windows-x64.zip)** · [All releases](https://github.com/xak1234/DriveFind/releases)

![DriveFind searching for “invoice” with Files and Folders ticked. A yellow folder and two blue PDF document icons appear in the results.](docs/drivefind.png)

## Use

1. Extract the ZIP and run **DriveFind.exe**. Choose **Drives…**, tick one or more drives and click **Apply**. You can search while the first scan runs in the background.
2. Type part of a name into **Find**. Exact names appear first.
3. Leave **Files** and **Folders** ticked to search both, or clear either checkbox to narrow your results. Folders have a yellow tabbed icon and files have a blue document icon.
4. Double-click a result to select it in Explorer, or select it and click **Copy path**. **Ctrl+F** focuses the search field. In the results list, **Enter** shows the item in Explorer and **Ctrl+C** copies the full path.
5. Close the window with **×** to keep indexing in the notification area. Click the tray icon to reopen the window. Right-click the icon and choose **Exit** to stop the app.

**Index → Start at Windows sign-in** starts DriveFind in the tray when you next sign in. It is off by default. If you move the executable after enabling it, enable it again from the new location.

### Search examples

| Type | What it finds |
| --- | --- |
| `invoice` | Names such as `Invoice archive` and `Invoice-April.pdf`. |
| `.pdf` | Names containing the literal text `.pdf`. |
| `accounts\april` | Names containing `april` whose parent path contains `accounts`. |
| `accounts\` | Items whose parent path contains `accounts`, including items in subfolders. |

Search ignores case and accepts either slash direction. Up to 250 results appear at once. A `+` beside the match count means there are more.

## What gets indexed

- DriveFind records filenames and folders accessible to the current Windows account. It reads directory metadata and leaves file contents unopened. Junctions and other reparse points appear by name. Their targets are skipped, which avoids directory loops.
- The local SQLite catalogue uses FTS5 trigram indexes for name and path fragments of three characters or more. Shorter fragments may take longer across large drives.
- The app watches selected drives for creates, deletes and renames. It checks the catalogue against the filesystem on startup, after missed changes and periodically. **Index → Rescan selected drives** requests a check immediately. If a drive cannot be watched, the app retries and uses periodic scans. The status line shows progress, offline drives and unreadable locations.
- Drive selections and the index live in `%LOCALAPPDATA%\DriveFind`. Unchecking a drive stops monitoring and hides its results. Offline drives are hidden. Reconnecting a drive checks its volume serial number before reusing the index.
- To reset everything, turn off sign-in startup if enabled, exit DriveFind and remove its local app data folder.

## Build and verify

Use Windows x64 with the Rust 1.98.0 MSVC toolchain, the Visual Studio C++ Build Tools and the Windows SDK. Cargo uses the dependencies pinned by `Cargo.lock`. SQLite and the C runtime are linked into the executable.

```powershell
git clone https://github.com/xak1234/DriveFind.git
cd DriveFind
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release
cargo build --locked --release
```

A normal Cargo build puts the executable at `target\release\drivefind.exe`.

### Minimal test

```powershell
cargo test --release --locked finds_filename_and_folder_without_reading_contents
```

The test creates `Accounts\Invoice-April.pdf` in a temporary folder, indexes it, and checks that `VOICE-ap` and `accounts/april` find it. It also checks that words appearing only inside the file produce zero results. The expected result includes these lines.

```text
test tests::finds_filename_and_folder_without_reading_contents ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 11 filtered out
```

The regular suite has eleven tests. A separate timing run creates one million synthetic catalogue entries and looks up 100 distinct filename substrings. It reports database search time in microseconds.

```powershell
cargo test --release --locked benchmark_indexed_queries -- --ignored --nocapture
```

## Source layout

| Module | Responsibility |
| --- | --- |
| `src/main.rs` | Starts the desktop app and reports startup errors. |
| `src/ui.rs`, `src/ui/controls.rs`, `src/ui/picker.rs` | Native main window, file/folder filters, drive checkboxes, keyboard input, results and system tray. |
| `src/ui/theme.rs` | Dark colours, native control rendering and menu appearance. |
| `src/engine.rs` | Background scanner, filesystem notifications, drive changes and cancellable search requests. |
| `src/catalog.rs`, `src/schema.sql` | SQLite catalogue, per-directory reconciliation, transactions, volume identity and lossless Windows path storage. |
| `src/search.rs` | Literal filename and folder queries, exact-name ranking and result limits. The catalogue uses SQLite FTS5 trigram indexes for substring lookups. |
| `src/windows.rs` | Drive enumeration, Explorer selection, clipboard and per-user sign-in startup. |
| `src/tests.rs` | Filesystem, persistence, search and volume-change tests, plus the optional performance run. |
| `build.rs`, `drivefind.rc`, `assets/` | Windows dialog resources, icon, version information and application manifest. |

## License

DriveFind is released under the [MIT License](LICENSE). Dependency licences and copyright notices are included in [THIRD-PARTY.txt](THIRD-PARTY.txt).
