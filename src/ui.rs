//! A modeless Win32 dialog, native drive picker and Explorer notification-area icon.
mod controls;
mod picker;
mod theme;

use crate::{
    catalog::{self, Result, Roots},
    engine::{Command, Engine, Report, Update},
    search::{EntryFilter, Hit},
    windows::{self, wide},
};
use std::{
    cell::RefCell,
    io,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        mpsc::{self, Receiver},
        Arc,
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{
        Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        Diagnostics::Debug::{GetErrorMode, SetErrorMode, SEM_FAILCRITICALERRORS},
        LibraryLoader::GetModuleHandleW,
        Threading::CreateMutexW,
    },
    UI::{
        Controls::*,
        Input::KeyboardAndMouse::{
            EnableWindow, GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_RETURN,
        },
        Shell::*,
        WindowsAndMessaging::*,
    },
};

const WAKE: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
// The Windows SDK defines NIN_KEYSELECT as NIN_SELECT | NINF_KEY.
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
const SHOW: u32 = WM_APP + 3;
const DEBOUNCE: usize = 1;
const FIND: i32 = 1001;
const DRIVES: i32 = 1002;
const LIST: i32 = 1003;
const REVEAL: i32 = 1004;
const COPY: i32 = 1005;
const PROGRESS: i32 = 1006;
const MATCHES: i32 = 1007;
const FILES: i32 = 1008;
const FOLDERS: i32 = 1009;
const HIDE: i32 = 1010;
const EXIT: i32 = 1011;
const RESCAN: i32 = 1012;
const SIGN_IN: i32 = 1013;
thread_local! {static APP: RefCell<Option<App>>=const {RefCell::new(None)};}

struct MutexHandle(HANDLE);
impl Drop for MutexHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub fn run() -> Result<()> {
    unsafe {
        SetErrorMode(GetErrorMode() | SEM_FAILCRITICALERRORS);
    }
    let background = std::env::args_os().skip(1).any(|s| s == "--tray");
    let mutex_name = wide(r"Local\DriveFind.Desktop.1");
    let mutex = unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) };
    if mutex.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _mutex = MutexHandle(mutex);
    if existing {
        if !background {
            let class = wide("#32770");
            let title = wide("DriveFind");
            for _ in 0..30 {
                let h = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
                if !h.is_null() {
                    unsafe {
                        SetForegroundWindow(h);
                        PostMessageW(h, SHOW, 0, 0);
                    }
                    break;
                }
                thread::sleep(Duration::from_millis(60));
            }
        }
        return Ok(());
    }
    let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
    if hr < 0 {
        return Err(format!("Windows shell initialisation failed (0x{:08X}).", hr as u32).into());
    }
    let _com = Apartment;
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or("Windows did not provide a local application data folder.")?;
    let data = PathBuf::from(local).join("DriveFind");
    std::fs::create_dir_all(&data)?;
    let file = data.join("index.sqlite3");
    let db = catalog::open_writer(&file)?;
    db.execute("UPDATE roots SET online=0 WHERE online<>0", [])?;
    let roots = catalog::selected(&db)?;
    let ic = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES | ICC_STANDARD_CLASSES,
    };
    if unsafe { InitCommonControlsEx(&ic) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let h = unsafe {
        CreateDialogParamW(
            GetModuleHandleW(null()),
            windows::resource(102),
            null_mut(),
            Some(dialog),
            0,
        )
    };
    if h.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let (send, recv) = mpsc::channel();
    let address = h as usize;
    let report: Report = Arc::new(move |msg| {
        if send.send(msg).is_ok() {
            unsafe {
                PostMessageW(address as HWND, WAKE, 0, 0);
            }
        }
    });
    let engine = Engine::start(db, file, data, report)?;
    let mut app = App {
        h,
        engine,
        recv,
        roots,
        hits: Vec::new(),
        text: String::new(),
        filter: EntryFilter::All,
        ticket: 0,
        revision: 0,
        requested: None,
        searching: false,
        timer: false,
        tray: false,
        in_tray: false,
        explorer: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
    };
    app.init()?;
    let visible = !background || !app.tray;
    app.in_tray = !visible;
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    if visible {
        unsafe {
            SetWindowPos(
                h,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            SetFocus(controls::child(h, FIND));
        }
    }
    let mut msg = MSG::default();
    let mut failure = None;
    loop {
        let status = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if status == 0 {
            break;
        }
        if status < 0 {
            failure = Some(io::Error::last_os_error());
            break;
        }
        if shortcut(h, &msg) {
            continue;
        }
        unsafe {
            if IsDialogMessageW(h, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    APP.with(|cell| cell.borrow_mut().take());
    if let Some(e) = failure {
        Err(e.into())
    } else {
        Ok(())
    }
}

fn shortcut(h: HWND, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN {
        return false;
    }
    let focus = unsafe { GetFocus() };
    let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
    if ctrl && msg.wParam == usize::from(b'F') {
        unsafe {
            let edit = controls::child(h, FIND);
            SetFocus(edit);
            SendMessageW(edit, EM_SETSEL, 0, -1);
        }
        return true;
    }
    let cmd = if focus == controls::child(h, LIST) {
        if ctrl && msg.wParam == usize::from(b'C') {
            Some(COPY)
        } else if msg.wParam == usize::from(VK_RETURN) {
            Some(REVEAL)
        } else {
            None
        }
    } else {
        None
    };
    if let Some(cmd) = cmd {
        unsafe {
            PostMessageW(h, WM_COMMAND, cmd as usize, 0);
        }
        true
    } else {
        false
    }
}

struct App {
    h: HWND,
    engine: Engine,
    recv: Receiver<Update>,
    roots: Roots,
    hits: Vec<Hit>,
    text: String,
    filter: EntryFilter,
    ticket: u64,
    revision: u64,
    requested: Option<u64>,
    searching: bool,
    timer: bool,
    tray: bool,
    in_tray: bool,
    explorer: u32,
}

impl App {
    fn init(&mut self) -> Result<()> {
        let h = self.h;
        let list = controls::child(h, LIST);
        unsafe {
            CheckDlgButton(h, FILES, BST_CHECKED);
            CheckDlgButton(h, FOLDERS, BST_CHECKED);
            SendMessageW(
                list,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                0,
                (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_LABELTIP) as isize,
            );
            SendMessageW(
                controls::child(h, FIND),
                EM_SETCUEBANNER,
                1,
                wide(r"Filename or folder\filename").as_ptr() as isize,
            );
            SendMessageW(controls::child(h, FIND), EM_SETLIMITTEXT, 1024, 0);
            for (slot, pixels) in [(ICON_SMALL, 16), (ICON_BIG, 32)] {
                let icon = LoadImageW(
                    GetModuleHandleW(null()),
                    windows::resource(1),
                    IMAGE_ICON,
                    pixels,
                    pixels,
                    LR_SHARED,
                );
                SendMessageW(h, WM_SETICON, slot as usize, icon as isize);
            }
        }
        controls::install_result_icons(list)?;
        controls::column(list, 0, "Name", 180);
        controls::column(list, 1, "Folder", 300);
        unsafe {
            theme::style_header(list);
        }
        controls::layout(h);
        self.buttons();
        self.sync_menu();
        controls::set(
            h,
            PROGRESS,
            if self.roots.is_empty() {
                "Choose drives to start indexing"
            } else {
                "Opening index…"
            },
        );
        self.tray = add_tray(h);
        Ok(())
    }
    fn list(&self) -> HWND {
        controls::child(self.h, LIST)
    }
    fn sync_menu(&self) {
        let flags = if windows::starts_at_sign_in() {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
        unsafe {
            CheckMenuItem(GetMenu(self.h), SIGN_IN as u32, MF_BYCOMMAND | flags);
        }
    }
    fn buttons(&self) {
        let ok = controls::selected(self.list()).is_some_and(|i| i < self.hits.len());
        unsafe {
            EnableWindow(controls::child(self.h, REVEAL), ok as i32);
            EnableWindow(controls::child(self.h, COPY), ok as i32);
        }
    }
    fn fill(&mut self, hits: Vec<Hit>) {
        if hits == self.hits {
            return;
        }
        let list = self.list();
        let selected = controls::selected(list)
            .and_then(|i| self.hits.get(i))
            .cloned();
        unsafe {
            SendMessageW(list, WM_SETREDRAW, 0, 0);
            SendMessageW(list, LVM_DELETEALLITEMS, 0, 0);
        }
        for (i, hit) in hits.iter().enumerate() {
            controls::row(
                list,
                i,
                &hit.name,
                Some(hit.folder.as_os_str()),
                Some(i32::from(hit.is_folder)),
            );
            if selected.as_ref() == Some(hit) {
                controls::state(
                    list,
                    i,
                    LVIS_SELECTED | LVIS_FOCUSED,
                    LVIS_SELECTED | LVIS_FOCUSED,
                );
            }
        }
        self.hits = hits;
        unsafe {
            SendMessageW(list, WM_SETREDRAW, 1, 0);
        }
        controls::repaint(list);
        self.buttons();
    }
    fn arm(&mut self, ms: u32) {
        unsafe {
            SetTimer(self.h, DEBOUNCE, ms, None);
        }
        self.timer = true;
    }
    fn input(&mut self) {
        self.filter = unsafe {
            EntryFilter::from_checks(
                IsDlgButtonChecked(self.h, FILES) == BST_CHECKED,
                IsDlgButtonChecked(self.h, FOLDERS) == BST_CHECKED,
            )
        };
        self.ticket = self.engine.invalidate();
        self.text = controls::text(controls::child(self.h, FIND));
        self.requested = None;
        self.searching = false;
        self.fill(Vec::new());
        if self.text.trim().is_empty() || self.filter == EntryFilter::None {
            unsafe {
                KillTimer(self.h, DEBOUNCE);
            }
            self.timer = false;
            controls::set(
                self.h,
                MATCHES,
                if self.filter == EntryFilter::None {
                    "Select Files or Folders"
                } else {
                    ""
                },
            );
        } else {
            controls::set(self.h, MATCHES, "Searching…");
            self.arm(100);
        }
    }
    fn refresh(&mut self) {
        if self.requested != Some(self.revision)
            && !self.text.trim().is_empty()
            && self.filter != EntryFilter::None
            && !self.searching
            && !self.timer
            && !self.in_tray
        {
            self.arm(70);
        }
    }
    fn search(&mut self) {
        unsafe {
            KillTimer(self.h, DEBOUNCE);
        }
        self.timer = false;
        if self.text.trim().is_empty() || self.filter == EntryFilter::None || self.in_tray {
            return;
        }
        self.ticket = self.engine.invalidate();
        self.searching = true;
        self.requested = Some(self.revision);
        self.engine
            .query(self.ticket, self.text.clone(), self.filter);
    }
    fn updates(&mut self) {
        while let Ok(msg) = self.recv.try_recv() {
            match msg {
                Update::Status(status, revision) => {
                    self.revision = revision;
                    controls::set(self.h, PROGRESS, &status);
                }
                Update::Failed(e) => {
                    controls::set(self.h, PROGRESS, &e);
                }
                Update::Found(ticket, result, elapsed) if ticket == self.ticket => {
                    self.searching = false;
                    match result {
                        Ok(m) => {
                            let n = m.hits.len();
                            let suffix = if m.more { "+" } else { "" };
                            let plural = if n == 1 { "match" } else { "matches" };
                            let ms = elapsed.as_millis();
                            let timing = if ms == 0 {
                                String::from("<1 ms")
                            } else {
                                format!("{ms} ms")
                            };
                            let s = format!("{n}{suffix} {plural}  ·  {timing}");
                            self.fill(m.hits);
                            controls::set(self.h, MATCHES, &s);
                        }
                        Err(e) => {
                            self.fill(Vec::new());
                            controls::set(self.h, MATCHES, &format!("Search failed: {e}"));
                        }
                    }
                }
                Update::Found(..) => {}
            }
        }
        self.refresh();
    }
    fn show(&mut self) {
        self.in_tray = false;
        unsafe {
            ShowWindow(
                self.h,
                if IsIconic(self.h) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            SetForegroundWindow(self.h);
            SetFocus(controls::child(self.h, FIND));
        }
        self.refresh();
    }
    fn hide(&mut self) {
        if !self.tray {
            self.tray = add_tray(self.h);
        }
        self.in_tray = self.tray;
        unsafe {
            ShowWindow(self.h, if self.tray { SW_HIDE } else { SW_MINIMIZE });
        }
    }
    fn command(&mut self, id: i32) {
        let h = self.h;
        match id {
            DRIVES => {
                match picker::choose(h, &self.roots) {
                    Ok(Some(roots)) if self.roots != roots => {
                        if self
                            .engine
                            .control
                            .send(Command::Select(roots.clone()))
                            .is_ok()
                        {
                            self.roots = roots;
                            self.fill(Vec::new());
                            controls::set(h, PROGRESS, "Updating drives…");
                            unsafe {
                                KillTimer(h, DEBOUNCE);
                            }
                            self.timer = false;
                            controls::set(h, MATCHES, "");
                            // The writer's committed revision schedules the next search.
                            self.ticket = self.engine.invalidate();
                            self.searching = false;
                            self.requested = Some(self.revision);
                        } else {
                            windows::alert(
                                h,
                                "The index worker has stopped. Restart DriveFind to try again.",
                            );
                        }
                    }
                    Err(e) => windows::alert(h, &e.to_string()),
                    _ => {}
                }
                unsafe {
                    PostMessageW(h, WAKE, 0, 0);
                }
            }
            COPY | REVEAL => {
                if let Some(hit) = controls::selected(self.list()).and_then(|i| self.hits.get(i)) {
                    let path = hit.path();
                    let result = if id == COPY {
                        windows::copy_path(h, &path)
                    } else {
                        windows::reveal(&path)
                    };
                    if let Err(e) = result {
                        windows::alert(h, &e.to_string());
                    }
                }
            }
            IDOK if !self.hits.is_empty() => {
                controls::state(
                    self.list(),
                    0,
                    LVIS_SELECTED | LVIS_FOCUSED,
                    LVIS_SELECTED | LVIS_FOCUSED,
                );
                unsafe {
                    SetFocus(self.list());
                }
                self.buttons();
            }
            HIDE | IDCANCEL => self.hide(),
            EXIT => unsafe {
                DestroyWindow(h);
            },
            RESCAN => {
                if self.engine.control.send(Command::Rescan).is_err() {
                    windows::alert(
                        h,
                        "The index worker has stopped. Restart DriveFind to try again.",
                    );
                }
            }
            SIGN_IN => {
                if let Err(e) = windows::set_sign_in(!windows::starts_at_sign_in()) {
                    windows::alert(h, &e.to_string());
                }
                self.sync_menu();
            }
            _ => {}
        }
    }
    fn tray_event(&mut self, event: u32) {
        if matches!(
            event,
            NIN_SELECT | KEY_SELECT | WM_LBUTTONUP | WM_LBUTTONDBLCLK
        ) {
            self.show();
            return;
        }
        if !matches!(event, WM_CONTEXTMENU | WM_RBUTTONUP) {
            return;
        }
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, 1, wide("Open DriveFind").as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 2, wide("Exit").as_ptr());
            theme::style_menu(menu, false);
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            SetForegroundWindow(self.h);
            let item = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                self.h,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(self.h, WM_NULL, 0, 0);
            match item {
                1 => self.show(),
                2 => {
                    PostMessageW(self.h, WM_COMMAND, EXIT as usize, 0);
                }
                _ => {}
            }
        }
    }
}
fn tray_data(h: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        ..Default::default()
    }
}
fn add_tray(h: HWND) -> bool {
    unsafe {
        let mut n = tray_data(h);
        n.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        n.uCallbackMessage = TRAY;
        n.hIcon = LoadImageW(
            GetModuleHandleW(null()),
            windows::resource(1),
            IMAGE_ICON,
            16,
            16,
            LR_SHARED,
        );
        let tip = wide("DriveFind");
        n.szTip[..tip.len()].copy_from_slice(&tip);
        if Shell_NotifyIconW(NIM_ADD, &n) == 0 {
            return false;
        }
        n.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &n);
        true
    }
}

/// While a native control sends a synchronous nested notification, the outer handler owns App.
/// Deferred worker messages are drained again when a modal picker closes.
unsafe extern "system" fn dialog(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(reply) = theme::message(h, msg, w, l) {
        return reply;
    }
    match msg {
        WM_INITDIALOG => {
            theme::init(h, controls::child(h, LIST));
            return 1;
        }
        WM_DESTROY => {
            Shell_NotifyIconW(NIM_DELETE, &tray_data(h));
            PostQuitMessage(0);
            return 1;
        }
        WM_GETMINMAXINFO => {
            if l != 0 {
                let m = &mut *(l as *mut MINMAXINFO);
                m.ptMinTrackSize.x = controls::scale(h, 475);
                m.ptMinTrackSize.y = controls::scale(h, 285);
            }
            return 0;
        }
        _ => {}
    }
    APP.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return 0;
        };
        let Some(app) = slot.as_mut() else { return 0 };
        if msg == app.explorer && msg != 0 {
            app.tray = add_tray(h);
            if !app.tray && app.in_tray {
                app.in_tray = false;
                ShowWindow(h, SW_SHOWMINNOACTIVE);
                app.refresh();
            }
            return 1;
        }
        match msg {
            WM_SIZE => {
                if w != SIZE_MINIMIZED as usize {
                    controls::layout(h);
                }
                1
            }
            WM_CLOSE => {
                app.hide();
                1
            }
            WAKE => {
                app.updates();
                1
            }
            SHOW => {
                app.show();
                1
            }
            TRAY => {
                app.tray_event((l as u32) & 0xffff);
                1
            }
            WM_TIMER if w == DEBOUNCE => {
                app.search();
                1
            }
            WM_COMMAND => {
                let id = (w & 0xffff) as i32;
                if id == FIND {
                    if (w >> 16) as u32 == EN_CHANGE {
                        app.input();
                    }
                } else if matches!(id, FILES | FOLDERS) && (w >> 16) as u32 == BN_CLICKED {
                    app.input();
                } else if id != LIST {
                    app.command(id);
                }
                1
            }
            WM_NOTIFY if l != 0 => {
                let hdr = &*(l as *const NMHDR);
                if hdr.idFrom == LIST as usize {
                    if hdr.code == NM_DBLCLK {
                        app.command(REVEAL);
                    } else if hdr.code == LVN_ITEMCHANGED {
                        app.buttons();
                    }
                }
                0
            }
            _ => 0,
        }
    })
}
