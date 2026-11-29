use crate::windows::wide;
use std::{ffi::OsStr, ptr::null};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::InvalidateRect,
    UI::{Controls::*, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

pub fn child(h: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(h, id) }
}

pub fn set(h: HWND, id: i32, s: &str) {
    unsafe {
        SetDlgItemTextW(h, id, wide(s).as_ptr());
    }
}

pub fn text(h: HWND) -> String {
    unsafe {
        let mut buf = vec![0; GetWindowTextLengthW(h).max(0) as usize + 1];
        let len = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

pub fn column(list: HWND, index: usize, name: &str, width: i32) {
    let mut text = wide(name);
    let col = LVCOLUMNW {
        mask: LVCF_TEXT | LVCF_WIDTH,
        cx: width,
        pszText: text.as_mut_ptr(),
        ..Default::default()
    };
    unsafe {
        SendMessageW(list, LVM_INSERTCOLUMNW, index, &col as *const _ as isize);
    }
}

pub fn install_result_icons(list: HWND) -> std::io::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let size = scale(list, 20);
    unsafe {
        let images = ImageList_Create(size, size, ILC_COLOR32 | ILC_MASK, 2, 0);
        if images == 0 {
            return Err(std::io::Error::other(
                "Windows could not allocate result icons.",
            ));
        }
        ImageList_SetBkColor(images, CLR_NONE as u32);
        for id in [2, 3] {
            let icon = LoadImageW(
                GetModuleHandleW(null()),
                crate::windows::resource(id),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            );
            if icon.is_null() {
                let err = std::io::Error::last_os_error();
                ImageList_Destroy(images);
                return Err(err);
            }
            let index = ImageList_ReplaceIcon(images, -1, icon);
            DestroyIcon(icon);
            if index < 0 {
                ImageList_Destroy(images);
                return Err(std::io::Error::other(
                    "Windows could not add a result icon.",
                ));
            }
        }
        // The list view owns this image list and destroys it with the control.
        SendMessageW(list, LVM_SETIMAGELIST, LVSIL_SMALL as usize, images);
    }
    Ok(())
}

pub fn row(list: HWND, index: usize, name: &OsStr, detail: Option<&OsStr>, image: Option<i32>) {
    let mut text = wide(name);
    let mut item = LVITEMW {
        mask: LVIF_TEXT | if image.is_some() { LVIF_IMAGE } else { 0 },
        iImage: image.unwrap_or(0),
        iItem: index as i32,
        pszText: text.as_mut_ptr(),
        ..Default::default()
    };
    unsafe {
        SendMessageW(list, LVM_INSERTITEMW, 0, &item as *const _ as isize);
    }
    if let Some(detail) = detail {
        let mut text = wide(detail);
        item.iSubItem = 1;
        item.pszText = text.as_mut_ptr();
        unsafe {
            SendMessageW(list, LVM_SETITEMTEXTW, index, &item as *const _ as isize);
        }
    }
}

pub fn state(list: HWND, index: usize, mask: u32, value: u32) {
    let item = LVITEMW {
        state: value,
        stateMask: mask,
        ..Default::default()
    };
    unsafe {
        SendMessageW(list, LVM_SETITEMSTATE, index, &item as *const _ as isize);
    }
}
pub fn selected(list: HWND) -> Option<usize> {
    let n = unsafe { SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) };
    usize::try_from(n).ok()
}

pub fn repaint(h: HWND) {
    unsafe {
        InvalidateRect(h, null(), 1);
    }
}
pub fn scale(h: HWND, value: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    (value * dpi as i32 + 48) / 96
}

pub fn layout(h: HWND) {
    let mut rect = RECT::default();
    unsafe {
        GetClientRect(h, &mut rect);
    }
    let s = |n| scale(h, n);
    let w = rect.right;
    let hgt = rect.bottom;
    let m = s(12);
    let move_to = |id, x, y, width: i32, height: i32| unsafe {
        MoveWindow(child(h, id), x, y, width.max(1), height.max(1), 1);
    };
    move_to(1000, m, s(17), s(34), s(19));
    let narrow = w < s(555);
    let drives_x = w - m - s(85);
    let filters_x = if narrow { m } else { drives_x - s(140) };
    let filters_y = if narrow { s(42) } else { s(10) };
    let edit_end = if narrow { drives_x } else { filters_x };
    move_to(1001, m + s(37), s(11), edit_end - m - s(45), s(26));
    move_to(super::FILES, filters_x, filters_y, s(57), s(28));
    move_to(super::FOLDERS, filters_x + s(61), filters_y, s(72), s(28));
    move_to(1002, w - m - s(85), s(10), s(85), s(28));
    let bottom = hgt - m;
    let list_y = s(if narrow { 78 } else { 48 });
    move_to(1003, m, list_y, w - 2 * m, bottom - list_y - s(64));
    move_to(1006, m, bottom - s(57), w - 2 * m, s(21));
    move_to(1007, m, bottom - s(25), w - 2 * m - s(213), s(23));
    move_to(1004, w - m - s(205), bottom - s(29), s(122), s(29));
    move_to(1005, w - m - s(76), bottom - s(29), s(76), s(29));
    let list = child(h, 1003);
    let mut r = RECT::default();
    unsafe {
        GetClientRect(list, &mut r);
        let avail = (r.right - s(5)).max(s(160));
        let name = (avail * 38 / 100).max(s(105));
        SendMessageW(list, LVM_SETCOLUMNWIDTH, 0, name as isize);
        SendMessageW(
            list,
            LVM_SETCOLUMNWIDTH,
            1,
            (avail - name).max(s(50)) as isize,
        );
    }
}
