//! Dark colours for real Win32 controls. Windows still owns their input, focus and accessibility.
use super::{controls, COPY, DRIVES, FILES, FOLDERS, REVEAL};
use crate::windows::wide;
use std::{cell::RefCell, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, SIZE, WPARAM},
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        Controls::*,
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}
const BACK: COLORREF = rgb(24, 28, 33);
const FIELD: COLORREF = rgb(17, 21, 25);
const SURFACE: COLORREF = rgb(39, 46, 53);
const HOT: COLORREF = rgb(55, 68, 75);
const BORDER: COLORREF = rgb(77, 89, 99);
const TEXT: COLORREF = rgb(237, 242, 244);
const MUTED: COLORREF = rgb(181, 193, 201);
const DISABLED: COLORREF = rgb(141, 151, 158);
const ACCENT: COLORREF = rgb(143, 221, 190);
const SELECTION: COLORREF = rgb(42, 73, 69);

struct Brushes {
    back: HBRUSH,
    field: HBRUSH,
}
impl Drop for Brushes {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.back);
            DeleteObject(self.field);
        }
    }
}
thread_local! {
    static BRUSHES:Brushes=unsafe{Brushes{back:CreateSolidBrush(BACK),field:CreateSolidBrush(FIELD)}};
    static MENU_LABELS:RefCell<Vec<MenuLabel>>=const {RefCell::new(Vec::new())};
}
#[derive(PartialEq)]
struct MenuLabel {
    caption: String,
    bar: bool,
    separator: bool,
}

unsafe fn fill(dc: HDC, rect: &RECT, color: COLORREF) {
    SetDCBrushColor(dc, color);
    FillRect(dc, rect, GetStockObject(DC_BRUSH));
}
unsafe fn frame(dc: HDC, rect: &RECT, color: COLORREF) {
    SetDCBrushColor(dc, color);
    FrameRect(dc, rect, GetStockObject(DC_BRUSH));
}
unsafe fn font_from(dc: HDC, win: HWND) {
    let font = SendMessageW(win, WM_GETFONT, 0, 0);
    if font != 0 {
        SelectObject(dc, font as HGDIOBJ);
    }
}
unsafe fn label(dc: HDC, mut r: RECT, s: &str, flags: DRAW_TEXT_FORMAT, color: COLORREF) {
    let text = wide(s);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, color);
    DrawTextW(
        dc,
        text.as_ptr(),
        -1,
        &mut r,
        DT_SINGLELINE | DT_VCENTER | flags,
    );
}
unsafe fn tick(dc: HDC, r: RECT, color: COLORREF) {
    let width = r.right - r.left;
    let height = r.bottom - r.top;
    let pen = CreatePen(PS_SOLID, (width / 7).max(1), color);
    if !pen.is_null() {
        let old = SelectObject(dc, pen);
        MoveToEx(dc, r.left + width * 2 / 10, r.top + height / 2, null_mut());
        LineTo(dc, r.left + width * 4 / 10, r.top + height * 7 / 10);
        LineTo(dc, r.left + width * 8 / 10, r.top + height * 3 / 10);
        SelectObject(dc, old);
        DeleteObject(pen);
    }
}
unsafe fn checkbox(dc: HDC, rect: RECT, checked: bool, hot: bool) {
    fill(dc, &rect, if checked { ACCENT } else { FIELD });
    frame(dc, &rect, if checked || hot { ACCENT } else { MUTED });
    if checked {
        tick(dc, rect, FIELD);
    }
}

pub unsafe fn init(h: HWND, list: HWND) {
    let dark = 1u32;
    for (attr, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, dark),
        (DWMWA_CAPTION_COLOR, BACK),
        (DWMWA_TEXT_COLOR, TEXT),
    ] {
        DwmSetWindowAttribute(
            h,
            attr as u32,
            (&value as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
    // Unthemed list rendering observes explicit foreground/background colours even in light Windows themes.
    let empty = [0u16];
    SetWindowTheme(list, empty.as_ptr(), empty.as_ptr());
    SendMessageW(list, LVM_SETBKCOLOR, 0, FIELD as isize);
    SendMessageW(list, LVM_SETTEXTCOLOR, 0, TEXT as isize);
    SendMessageW(list, LVM_SETTEXTBKCOLOR, 0, FIELD as isize);
    borderless(list);
    let edit = controls::child(h, super::FIND);
    if !edit.is_null() {
        SetWindowTheme(edit, empty.as_ptr(), empty.as_ptr());
        borderless(edit);
        let inset = controls::scale(h, 5) as u32;
        SendMessageW(
            edit,
            EM_SETMARGINS,
            (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
            (inset | (inset << 16)) as isize,
        );
    }
    let menu = GetMenu(h);
    if !menu.is_null() {
        style_menu(menu, true);
        DrawMenuBar(h);
    }
}

unsafe fn borderless(h: HWND) {
    let style = GetWindowLongPtrW(h, GWL_STYLE);
    let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
    SetWindowLongPtrW(h, GWL_STYLE, style & !(WS_BORDER as isize));
    SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !(WS_EX_CLIENTEDGE as isize));
    SetWindowPos(
        h,
        null_mut(),
        0,
        0,
        0,
        0,
        SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

pub unsafe fn style_header(list: HWND) {
    let header = SendMessageW(list, LVM_GETHEADER, 0, 0) as HWND;
    if !header.is_null() {
        SetWindowSubclass(header, Some(header_proc), 1, 0);
        InvalidateRect(header, std::ptr::null(), 1);
    }
}

unsafe fn paint_header(header: HWND, dc: HDC) {
    let saved = SaveDC(dc);
    font_from(dc, header);
    let mut all = RECT::default();
    GetClientRect(header, &mut all);
    fill(dc, &all, SURFACE);
    let count = SendMessageW(header, HDM_GETITEMCOUNT, 0, 0);
    for i in 0..count as usize {
        let mut r = RECT::default();
        SendMessageW(header, HDM_GETITEMRECT, i, &mut r as *mut _ as isize);
        let mut buf = [0u16; 160];
        let mut item = HDITEMW {
            mask: HDI_TEXT,
            pszText: buf.as_mut_ptr(),
            cchTextMax: buf.len() as i32,
            ..Default::default()
        };
        SendMessageW(header, HDM_GETITEMW, i, &mut item as *mut _ as isize);
        let name =
            String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);
        let rule = RECT {
            left: r.right - 1,
            ..r
        };
        fill(dc, &rule, BORDER);
        r.left += controls::scale(header, 7);
        r.right -= controls::scale(header, 5);
        label(dc, r, &name, DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS, MUTED);
    }
    RestoreDC(dc, saved);
}

// Only the header's paint messages are overridden. Resizing, hit-testing and accessibility stay native.
unsafe extern "system" fn header_proc(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> isize {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            paint_header(h, dc);
            EndPaint(h, &ps);
            0
        }
        WM_PRINT | WM_PRINTCLIENT => {
            paint_header(h, w as HDC);
            0
        }
        WM_ERASEBKGND => 1,
        _ => DefSubclassProc(h, msg, w, l),
    }
}

unsafe fn paint_button(h: HWND, id: i32, n: &NMCUSTOMDRAW) {
    let win = n.hdr.hwndFrom;
    let dc = n.hdc;
    let saved = SaveDC(dc);
    font_from(dc, win);
    let mut r = RECT::default();
    GetClientRect(win, &mut r);
    let st = n.uItemState;
    let hot = st & CDIS_HOT != 0;
    let down = st & CDIS_SELECTED != 0;
    let disabled = st & CDIS_DISABLED != 0
        || windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(win) == 0;
    let ui = SendMessageW(win, WM_QUERYUISTATE, 0, 0);
    let flags = if ui & UISF_HIDEACCEL as isize != 0 {
        DT_HIDEPREFIX
    } else {
        0
    };
    let check = matches!(id, FILES | FOLDERS);
    let mut text = r;
    if check {
        fill(dc, &r, BACK);
        let side = controls::scale(h, 15);
        let left = controls::scale(h, 3);
        let top = (r.bottom - side) / 2;
        checkbox(
            dc,
            RECT {
                left,
                top,
                right: left + side,
                bottom: top + side,
            },
            SendMessageW(win, BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
            hot,
        );
        text.left = left + side + controls::scale(h, 6);
    } else {
        fill(
            dc,
            &r,
            if down {
                SELECTION
            } else if hot {
                HOT
            } else {
                SURFACE
            },
        );
        frame(
            dc,
            &r,
            if hot || st & CDIS_DEFAULT != 0 {
                ACCENT
            } else {
                BORDER
            },
        );
    }
    label(
        dc,
        text,
        &controls::text(win),
        flags | if check { DT_LEFT } else { DT_CENTER },
        if disabled { DISABLED } else { TEXT },
    );
    if st & CDIS_FOCUS != 0 && ui & UISF_HIDEFOCUS as isize == 0 {
        let mut focus = if check { text } else { r };
        InflateRect(&mut focus, -2, -2);
        frame(dc, &focus, ACCENT);
    }
    RestoreDC(dc, saved);
}

unsafe fn paint_drive(h: HWND, n: &NMCUSTOMDRAW) {
    let list = n.hdr.hwndFrom;
    let index = n.dwItemSpec;
    let dc = n.hdc;
    let saved = SaveDC(dc);
    font_from(dc, list);
    let mut r = RECT {
        left: LVIR_BOUNDS as i32,
        ..Default::default()
    };
    SendMessageW(list, LVM_GETITEMRECT, index, &mut r as *mut _ as isize);
    let mut client = RECT::default();
    GetClientRect(list, &mut client);
    r.right = client.right;
    let state = SendMessageW(
        list,
        LVM_GETITEMSTATE,
        index,
        (LVIS_STATEIMAGEMASK | LVIS_SELECTED | LVIS_FOCUSED) as isize,
    ) as u32;
    fill(
        dc,
        &r,
        if state & LVIS_SELECTED != 0 {
            SELECTION
        } else {
            FIELD
        },
    );
    let side = controls::scale(h, 14);
    let left = r.left + controls::scale(h, 4);
    let top = (r.top + r.bottom - side) / 2;
    checkbox(
        dc,
        RECT {
            left,
            top,
            right: left + side,
            bottom: top + side,
        },
        (state & LVIS_STATEIMAGEMASK) >> 12 == 2,
        false,
    );
    let mut buf = [0u16; 128];
    let mut item = LVITEMW {
        pszText: buf.as_mut_ptr(),
        cchTextMax: buf.len() as i32,
        ..Default::default()
    };
    let len =
        SendMessageW(list, LVM_GETITEMTEXTW, index, &mut item as *mut _ as isize).max(0) as usize;
    let mut text = r;
    text.left = left + side + controls::scale(h, 7);
    label(
        dc,
        text,
        &String::from_utf16_lossy(&buf[..len]),
        DT_LEFT | DT_NOPREFIX,
        TEXT,
    );
    if state & LVIS_FOCUSED != 0
        && SendMessageW(list, WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0
    {
        frame(dc, &r, ACCENT);
    }
    RestoreDC(dc, saved);
}

pub unsafe fn style_menu(menu: HMENU, bar: bool) {
    let info = MENUINFO {
        cbSize: size_of::<MENUINFO>() as u32,
        fMask: MIM_BACKGROUND,
        hbrBack: BRUSHES.with(|b| b.back),
        ..Default::default()
    };
    SetMenuInfo(menu, &info);
    for pos in 0..GetMenuItemCount(menu) {
        let mut item = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_SUBMENU,
            ..Default::default()
        };
        if GetMenuItemInfoW(menu, pos as u32, 1, &mut item) == 0 {
            continue;
        }
        if !item.hSubMenu.is_null() {
            style_menu(item.hSubMenu, false);
        }
        let mut text = [0u16; 128];
        let len = GetMenuStringW(
            menu,
            pos as u32,
            text.as_mut_ptr(),
            text.len() as i32,
            MF_BYPOSITION,
        )
        .max(0) as usize;
        let entry = MenuLabel {
            caption: String::from_utf16_lossy(&text[..len]),
            bar,
            separator: item.fType & MFT_SEPARATOR != 0,
        };
        item.dwItemData = MENU_LABELS.with(|labels| {
            let mut labels = labels.borrow_mut();
            if let Some(i) = labels.iter().position(|e| *e == entry) {
                i + 1
            } else {
                labels.push(entry);
                labels.len()
            }
        });
        item.fMask = MIIM_FTYPE | MIIM_DATA;
        item.fType |= MFT_OWNERDRAW;
        SetMenuItemInfoW(menu, pos as u32, 1, &item);
    }
}

unsafe fn measure_menu(h: HWND, item: &mut MEASUREITEMSTRUCT, m: &MenuLabel) {
    let s = |n| controls::scale(h, n);
    let dc = GetDC(h);
    let saved = SaveDC(dc);
    font_from(dc, h);
    let caption = wide(m.caption.replace('&', ""));
    let mut size = SIZE::default();
    GetTextExtentPoint32W(dc, caption.as_ptr(), (caption.len() - 1) as i32, &mut size);
    RestoreDC(dc, saved);
    ReleaseDC(h, dc);
    item.itemWidth = (size.cx + s(if m.bar { 9 } else { 42 })) as u32;
    item.itemHeight = if m.separator {
        s(8)
    } else {
        s(if m.bar { 22 } else { 27 }).max(size.cy + s(4))
    } as u32;
}
unsafe fn draw_menu(h: HWND, item: &DRAWITEMSTRUCT, m: &MenuLabel) {
    let dc = item.hDC;
    let saved = SaveDC(dc);
    font_from(dc, h);
    let r = item.rcItem;
    let st = item.itemState;
    fill(
        dc,
        &r,
        if st & (ODS_HOTLIGHT | ODS_SELECTED) != 0 {
            HOT
        } else {
            BACK
        },
    );
    if m.separator {
        let top = (r.top + r.bottom) / 2;
        fill(
            dc,
            &RECT {
                left: r.left + 8,
                top,
                right: r.right - 8,
                bottom: top + 1,
            },
            BORDER,
        );
    } else {
        if st & ODS_CHECKED != 0 {
            let side = controls::scale(h, 17);
            let x = r.left + controls::scale(h, 5);
            let y = (r.top + r.bottom - side) / 2;
            tick(
                dc,
                RECT {
                    left: x,
                    top: y,
                    right: x + side,
                    bottom: y + side,
                },
                ACCENT,
            );
        }
        let mut text = r;
        let align = if m.bar {
            DT_CENTER
        } else {
            text.left += controls::scale(h, 29);
            DT_LEFT
        };
        let flags = align
            | if st & ODS_NOACCEL != 0 {
                DT_HIDEPREFIX
            } else {
                0
            };
        label(
            dc,
            text,
            &m.caption,
            flags,
            if st & (ODS_DISABLED | ODS_GRAYED) != 0 {
                DISABLED
            } else {
                TEXT
            },
        );
    }
    RestoreDC(dc, saved);
}

// Dialog procedures return brushes directly for WM_CTLCOLOR*, and use DWLP_MSGRESULT for WM_NOTIFY.
pub unsafe fn message(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
    match msg {
        WM_CTLCOLORDLG => Some(BRUSHES.with(|b| b.back) as isize),
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let dc = w as HDC;
            let edit = msg == WM_CTLCOLOREDIT;
            SetTextColor(
                dc,
                if GetDlgCtrlID(l as HWND) == super::PROGRESS {
                    MUTED
                } else {
                    TEXT
                },
            );
            SetBkColor(dc, if edit { FIELD } else { BACK });
            Some(BRUSHES.with(|b| if edit { b.field } else { b.back }) as isize)
        }
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            GetClientRect(h, &mut r);
            let dc = w as HDC;
            fill(dc, &r, BACK);
            for id in [super::FIND, super::LIST, 1100] {
                let control = controls::child(h, id);
                if !control.is_null() {
                    let mut bounds = RECT::default();
                    GetWindowRect(control, &mut bounds);
                    MapWindowPoints(null_mut(), h, (&mut bounds as *mut RECT).cast::<POINT>(), 2);
                    InflateRect(&mut bounds, 1, 1);
                    frame(dc, &bounds, BORDER);
                }
            }
            Some(1)
        }
        WM_NOTIFY if l != 0 => {
            let hdr = &*(l as *const NMHDR);
            if hdr.code != NM_CUSTOMDRAW {
                return None;
            }
            let n = &*(l as *const NMCUSTOMDRAW);
            let id = GetDlgCtrlID(hdr.hwndFrom);
            let reply = match (id, n.dwDrawStage) {
                (FILES | FOLDERS | DRIVES | REVEAL | COPY | IDOK | IDCANCEL, CDDS_PREPAINT) => {
                    paint_button(h, id, n);
                    CDRF_SKIPDEFAULT
                }
                (1100, CDDS_PREPAINT) => CDRF_NOTIFYITEMDRAW,
                (1100, CDDS_ITEMPREPAINT) => {
                    paint_drive(h, n);
                    CDRF_SKIPDEFAULT
                }
                _ => return None,
            };
            SetWindowLongPtrW(h, DWLP_MSGRESULT as i32, reply as isize);
            Some(1)
        }
        WM_MENUCHAR if l != 0 => {
            let pressed = char::from_u32((w & 0xffff) as u32)?.to_ascii_lowercase();
            let menu = l as HMENU;
            for pos in 0..GetMenuItemCount(menu) {
                let mut item = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_DATA | MIIM_STATE,
                    ..Default::default()
                };
                if GetMenuItemInfoW(menu, pos as u32, 1, &mut item) == 0
                    || item.dwItemData == 0
                    || item.fState & MFS_DISABLED != 0
                {
                    continue;
                }
                let matches = MENU_LABELS.with(|v| {
                    v.borrow()
                        .get(item.dwItemData - 1)
                        .and_then(|m| m.caption.split_once('&'))
                        .and_then(|(_, s)| s.chars().next())
                        .is_some_and(|ch| ch.to_ascii_lowercase() == pressed)
                });
                if matches {
                    SetWindowLongPtrW(
                        h,
                        DWLP_MSGRESULT as i32,
                        ((MNC_EXECUTE as isize) << 16) | pos as isize,
                    );
                    return Some(1);
                }
            }
            None
        }
        WM_MEASUREITEM if l != 0 => {
            let item = &mut *(l as *mut MEASUREITEMSTRUCT);
            if item.CtlType != ODT_MENU {
                return None;
            }
            MENU_LABELS.with(|v| {
                v.borrow().get(item.itemData.checked_sub(1)?).map(|m| {
                    measure_menu(h, item, m);
                    1
                })
            })
        }
        WM_DRAWITEM if l != 0 => {
            let item = &*(l as *const DRAWITEMSTRUCT);
            if item.CtlType != ODT_MENU {
                return None;
            }
            MENU_LABELS.with(|v| {
                v.borrow().get(item.itemData.checked_sub(1)?).map(|m| {
                    draw_menu(h, item, m);
                    1
                })
            })
        }
        _ => None,
    }
}
