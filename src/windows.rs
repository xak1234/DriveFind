//! Small wrappers around native drive, shell and per-user Windows settings.
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND},
    Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        Ole::CF_UNICODETEXT,
        Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL},
    },
    UI::{
        Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems},
        WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
    },
};
use winreg::{
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE},
    RegKey,
};

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Numeric resource identifier encoded as MAKEINTRESOURCEW in the Windows SDK.
pub fn resource(id: u16) -> *const u16 {
    std::ptr::without_provenance(usize::from(id))
}

pub fn alert(owner: HWND, message: &str) {
    unsafe {
        MessageBoxW(
            owner,
            wide(message).as_ptr(),
            wide("DriveFind").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn background_priority() {
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

pub fn volume_serial(path: &Path) -> Option<u32> {
    let mut serial = 0;
    let ok = unsafe {
        GetVolumeInformationW(
            wide(path).as_ptr(),
            null_mut(),
            0,
            &mut serial,
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        )
    };
    (ok != 0).then_some(serial)
}

pub fn drives() -> Vec<(String, &'static str)> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| {
            let root = format!("{}:\\", char::from(b'A' + i));
            let kind = match unsafe { GetDriveTypeW(wide(&root).as_ptr()) } {
                2 => "Removable drive",
                3 => "Local disk",
                4 => "Network drive",
                5 => "Optical drive",
                6 => "RAM disk",
                _ => "Drive",
            };
            (root, kind)
        })
        .collect()
}

pub fn reveal(path: &Path) -> io::Result<()> {
    unsafe {
        let item = ILCreateFromPathW(wide(path).as_ptr());
        if item.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "This item is no longer available at its indexed path.",
            ));
        }
        let hr = SHOpenFolderAndSelectItems(item, 0, null(), 0);
        ILFree(item);
        if hr < 0 {
            return Err(io::Error::other(format!(
                "Explorer could not show the item (0x{:08X}).",
                hr as u32
            )));
        }
    }
    Ok(())
}

pub fn copy_path(owner: HWND, path: &Path) -> io::Result<()> {
    let text = wide(path);
    unsafe {
        if OpenClipboard(owner) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            let mem = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
            if mem.is_null() {
                return Err(io::Error::last_os_error());
            }
            let dst = GlobalLock(mem) as *mut u16;
            if dst.is_null() {
                let e = io::Error::last_os_error();
                GlobalFree(mem);
                return Err(e);
            }
            std::ptr::copy_nonoverlapping(text.as_ptr(), dst, text.len());
            GlobalUnlock(mem);
            if EmptyClipboard() == 0 || SetClipboardData(u32::from(CF_UNICODETEXT), mem).is_null() {
                let e = io::Error::last_os_error();
                GlobalFree(mem);
                return Err(e);
            }
            Ok(())
        })();
        CloseClipboard();
        result
    }
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
fn startup_command() -> io::Result<OsString> {
    let mut s = OsString::from("\"");
    s.push(std::env::current_exe()?);
    s.push("\" --tray");
    Ok(s)
}
pub fn starts_at_sign_in() -> bool {
    let read = || -> io::Result<bool> {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN, KEY_READ)?;
        let value: OsString = key.get_value("DriveFind")?;
        Ok(value == startup_command()?)
    };
    read().unwrap_or(false)
}
pub fn set_sign_in(enabled: bool) -> io::Result<()> {
    let (key, _) =
        RegKey::predef(HKEY_CURRENT_USER).create_subkey_with_flags(RUN, KEY_SET_VALUE)?;
    if enabled {
        key.set_value("DriveFind", &startup_command()?)
    } else {
        match key.delete_value("DriveFind") {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}
