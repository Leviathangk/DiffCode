//! The notifications of terminals nobody looks at (#134, #190): DiffCode's icon in the notification area with a
//! balloon, which Windows 10 and 11 show as one of their toasts and keep in the notification centre. The toast interface
//! itself needs a program that is packaged or registered with a Start menu shortcut of its own; this works for any copy.

use diffcode_ui::platform::Note;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICONDATAW_0, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, HICON, SM_CXICON, SM_CXSMICON, WM_APP, WM_USER,
};

/// What the icon sends the window.
pub const WM_NOTE: u32 = WM_APP + 2;
/// The icon chosen with the keyboard; the headers define it as this.
const NIN_KEYSELECT: u32 = WM_USER + 1;
const ICON_ID: u32 = 1;

pub struct Notes {
    hwnd: HWND,
    /// The note the icon is there for.
    shown: Option<Note>,
    /// The picture in its balloon. Windows draws that a while after it is asked to, and shows no balloon at all once the
    /// picture has gone, so it is kept until the next.
    picture: Option<HICON>,
}

impl Notes {
    pub fn new(hwnd: HWND) -> Notes {
        Notes { hwnd, shown: None, picture: None }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: ICON_ID, ..Default::default() }
    }

    /// Shows `note`, unless a DiffCode window (this one, a dialog of it, or another copy's) came to the front meanwhile.
    pub fn show(&mut self, note: &Note, dpi: u32) {
        if !note.in_front && diffcode_in_front() {
            return;
        }
        unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let mut icon = self.data();
            icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
            icon.uCallbackMessage = WM_NOTE;
            icon.hIcon = super::load_icon(instance.into(), SM_CXSMICON, dpi).unwrap_or_default();
            put(&mut icon.szTip, "DiffCode");
            // There already for an earlier note, unless Explorer was started again since.
            let there = self.shown.is_some() && Shell_NotifyIconW(NIM_MODIFY, &icon).as_bool();
            let there = there || Shell_NotifyIconW(NIM_ADD, &icon).as_bool();
            // The notification area keeps copies of its own of the icons.
            let _ = DestroyIcon(icon.hIcon);
            if !there {
                return;
            }
            icon.Anonymous = NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 };
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &icon);
            let mut balloon = self.data();
            balloon.uFlags = NIF_INFO | NIF_SHOWTIP;
            balloon.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME;
            let picture = super::load_icon(instance.into(), SM_CXICON, dpi);
            balloon.hBalloonIcon = picture.unwrap_or_default();
            put(&mut balloon.szInfoTitle, &note.title);
            put(&mut balloon.szInfo, &note.body);
            let _ = Shell_NotifyIconW(NIM_MODIFY, &balloon);
            self.keep_picture(picture);
        }
        self.shown = Some(note.clone());
    }

    /// The note whose balloon or icon was clicked, from the icon's message.
    pub fn clicked(&self, lparam: LPARAM) -> Option<Note> {
        let event = (lparam.0 & 0xFFFF) as u32;
        self.shown.clone().filter(|_| matches!(event, NIN_BALLOONUSERCLICK | NIN_SELECT | NIN_KEYSELECT))
    }

    /// The user is back, or the window goes: the icon leaves, and its notes with it.
    pub fn clear(&mut self) {
        if self.shown.take().is_some() {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            }
            self.keep_picture(None);
        }
    }

    fn keep_picture(&mut self, picture: Option<HICON>) {
        if let Some(old) = std::mem::replace(&mut self.picture, picture) {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    }
}

/// Copies `text` into one of the structure's fields, cut to fit between characters, a zero after it.
fn put(field: &mut [u16], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units);
        if at + units.len() >= field.len() {
            break;
        }
        field[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    field[at] = 0;
}

fn diffcode_in_front() -> bool {
    unsafe {
        let front = GetForegroundWindow();
        let mut process = 0;
        GetWindowThreadProcessId(front, Some(&mut process));
        let mut class = [0u16; 32];
        let len = GetClassNameW(front, &mut class).max(0) as usize;
        process == GetCurrentProcessId() || String::from_utf16_lossy(&class[..len]) == "DiffCodeWindow"
    }
}

#[cfg(test)]
mod tests {
    use super::put;

    #[test]
    fn text_is_cut_between_characters() {
        let text = |field: &[u16]| String::from_utf16(&field[..field.iter().position(|u| *u == 0).unwrap()]).unwrap();
        let mut field = [7u16; 6];
        put(&mut field, "shop");
        assert_eq!(text(&field), "shop");
        put(&mut field, "make 运行结束");
        assert_eq!(text(&field), "make ");
        // One character of two units has no room for its second.
        put(&mut field, "test😀");
        assert_eq!(text(&field), "test");
    }
}
