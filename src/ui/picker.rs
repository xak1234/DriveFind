use super::{controls, theme};
use crate::{catalog::Roots, windows};
use std::{collections::BTreeMap, ffi::OsStr};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::*, WindowsAndMessaging::*},
};

struct Picker {
    rows: Vec<(String, &'static str)>,
    selected: Roots,
}

pub fn choose(owner: HWND, selected: &Roots) -> std::io::Result<Option<Roots>> {
    let mut drives: BTreeMap<_, _> = windows::drives().into_iter().collect();
    for missing in selected {
        drives.entry(missing.clone()).or_insert("Offline");
    }
    let mut picker = Picker {
        rows: drives.into_iter().collect(),
        selected: selected.clone(),
    };
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(std::ptr::null()),
            windows::resource(103),
            owner,
            Some(dialog),
            &mut picker as *mut _ as isize,
        )
    };
    match result {
        -1 => Err(std::io::Error::last_os_error()),
        1 => Ok(Some(picker.selected)),
        _ => Ok(None),
    }
}

unsafe extern "system" fn dialog(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if let Some(reply) = theme::message(h, msg, w, l) {
        return reply;
    }
    let list = controls::child(h, 1100);
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(h, GWLP_USERDATA, l);
            theme::init(h, list);
            let p = &*(l as *const Picker);
            SendMessageW(
                list,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                0,
                (LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
            );
            let mut r = windows_sys::Win32::Foundation::RECT::default();
            GetClientRect(list, &mut r);
            controls::column(list, 0, "Drive", r.right - controls::scale(h, 22));
            for (i, (drive, kind)) in p.rows.iter().enumerate() {
                controls::row(
                    list,
                    i,
                    OsStr::new(&format!("{drive}     {kind}")),
                    None,
                    None,
                );
                controls::state(
                    list,
                    i,
                    LVIS_STATEIMAGEMASK,
                    if p.selected.contains(drive) {
                        0x2000
                    } else {
                        0x1000
                    },
                );
            }
            1
        }
        WM_COMMAND if (w & 0xffff) as i32 == IDOK => {
            let p = &mut *(GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Picker);
            p.selected = p
                .rows
                .iter()
                .enumerate()
                .filter_map(|(i, (s, _))| {
                    let bits =
                        SendMessageW(list, LVM_GETITEMSTATE, i, LVIS_STATEIMAGEMASK as isize);
                    (bits >> 12 == 2).then(|| s.clone())
                })
                .collect();
            EndDialog(h, 1);
            1
        }
        WM_CLOSE => {
            EndDialog(h, 0);
            1
        }
        WM_COMMAND if (w & 0xffff) as i32 == IDCANCEL => {
            EndDialog(h, 0);
            1
        }
        _ => 0,
    }
}
