//! The text field of the address bar. Windows' own EDIT control does the editing, with its
//! undo, input methods and clipboard, but always in the system's blue. So Frog paints it.

use std::cell::RefCell;

use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass, SUBCLASSPROC};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::theme::{Color, Theme};
use crate::util::h;

struct Style {
    text: COLORREF,
    dim: COLORREF,
    back: Color,
    selection: COLORREF,
    brush: HBRUSH,
    font: HFONT,
    /// Shown while the field is empty.
    hint: Vec<u16>,
}

thread_local! {
    /// One field is open at a time.
    static STYLE: RefCell<Option<Style>> = const { RefCell::new(None) };
}

fn free() {
    if let Some(s) = STYLE.with(|s| s.borrow_mut().take()) {
        unsafe {
            let _ = DeleteObject(s.brush.into());
            let _ = DeleteObject(s.font.into());
        }
    }
}

/// Makes a field inside `parent`, from `left` to `right` pixels and centred in a row `height`
/// pixels high. `size` is the letters' size in pixels. `keys` sees every message first.
#[allow(clippy::too_many_arguments)]
pub fn create(parent: HWND, left: i32, right: i32, height: i32, size: i32, text: &str, hint: &str, t: Theme, keys: SUBCLASSPROC) -> Result<HWND> {
    free();
    unsafe {
        let font = CreateFontW(-size, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI Variable Text"));
        STYLE.set(Some(Style {
            text: t.text.colorref(),
            dim: t.card.mix(t.text.alpha(1.0), 0.6).colorref(),
            back: t.card,
            selection: t.selection().colorref(),
            brush: CreateSolidBrush(t.card.colorref()),
            font,
            hint: hint.encode_utf16().collect(),
        }));
        // Exactly as high as a line, so the letters sit in the middle of the row.
        let dc = GetDC(Some(parent));
        let old = SelectObject(dc, font.into());
        let mut m = TEXTMETRICW::default();
        let _ = GetTextMetricsW(dc, &mut m);
        SelectObject(dc, old);
        ReleaseDC(Some(parent), dc);
        let line = m.tmHeight.max(size);
        let instance = GetModuleHandleW(None)?.into();
        let edit = CreateWindowExW(
            Default::default(), w!("EDIT"), &h(text),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            left, (height - line) / 2, right - left, line,
            Some(parent), None, Some(instance), None,
        )?;
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
        SendMessageW(edit, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
        let _ = SetWindowSubclass(edit, Some(proc), 2, 0);
        let _ = SetWindowSubclass(edit, keys, 1, 0);
        Ok(edit)
    }
}

pub fn text(edit: HWND) -> String {
    String::from_utf16_lossy(&units(edit))
}

fn units(edit: HWND) -> Vec<u16> {
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
        let n = GetWindowTextW(edit, &mut buf);
        buf.truncate(n as usize);
        buf
    }
}

/// Selects from one end to the other, with the caret at `to`. -1 is the end of the text.
pub fn select(edit: HWND, from: isize, to: isize) {
    unsafe {
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(from as usize)), Some(LPARAM(to)));
    }
}

/// Selects everything but keeps the caret, and with it the view, at the start: the start of an
/// address says where you are.
pub fn select_all(edit: HWND) {
    unsafe {
        SendMessageW(edit, SELECT_ALL, None, None);
    }
}

/// Ctrl+Backspace: deletes what's selected, or the word before the caret.
pub fn delete_word(edit: HWND) {
    let (mut from, mut to) = (0u32, 0u32);
    unsafe {
        SendMessageW(edit, EM_GETSEL, Some(WPARAM(&mut from as *mut _ as usize)), Some(LPARAM(&mut to as *mut _ as isize)));
        if from == to {
            let text = units(edit);
            from = word_start(&text[..(to as usize).min(text.len())]) as u32;
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(from as usize)), Some(LPARAM(to as isize)));
        }
        SendMessageW(edit, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(w!("").0 as isize)));
    }
}

/// Where the last word starts. Punctuation counts as a word of its own.
fn word_start(text: &[u16]) -> usize {
    let s = String::from_utf16_lossy(text);
    let rest = s.trim_end();
    let word = rest.trim_end_matches(char::is_alphanumeric);
    let word = if word.len() == rest.len() { rest.trim_end_matches(|c: char| !c.is_alphanumeric() && !c.is_whitespace()) } else { word };
    word.encode_utf16().count()
}

const SELECT_ALL: u32 = WM_APP + 1;

/// Presses Shift and Home at the end of the text, which is the one way to have the control
/// select everything with its caret at the start.
unsafe fn select_back(edit: HWND) {
    let end = GetWindowTextLengthW(edit);
    DefSubclassProc(edit, EM_SETSEL, WPARAM(end as usize), LPARAM(end as isize));
    let mut keys = [0u8; 256];
    let _ = GetKeyboardState(&mut keys);
    let mut held = keys;
    (held[VK_SHIFT.0 as usize], held[VK_CONTROL.0 as usize]) = (0x80, 0);
    let _ = SetKeyboardState(&held);
    DefSubclassProc(edit, WM_KEYDOWN, WPARAM(VK_HOME.0 as usize), LPARAM(0));
    let _ = SetKeyboardState(&keys);
}

/// Puts the caret where the control has it, which it doesn't do itself while it's kept from painting.
unsafe fn place_caret(edit: HWND) {
    let text = units(edit);
    let i = (SendMessageW(edit, EM_GETCARETINDEX, None, None).0.max(0) as usize).min(text.len());
    let start = if text.is_empty() { 0 } else { SendMessageW(edit, EM_POSFROMCHAR, Some(WPARAM(0)), Some(LPARAM(0))).0 as i16 as i32 };
    let mut size = SIZE::default();
    let mut rc = RECT::default();
    let _ = GetClientRect(edit, &mut rc);
    STYLE.with_borrow(|s| {
        let Some(s) = s else { return };
        let dc = GetDC(Some(edit));
        let old = SelectObject(dc, s.font.into());
        let _ = GetTextExtentPoint32W(dc, &text[..i], &mut size);
        SelectObject(dc, old);
        ReleaseDC(Some(edit), dc);
    });
    let _ = SetCaretPos((start + size.cx).clamp(0, (rc.right - 1).max(0)), 0);
}

/// For WM_CTLCOLOREDIT, which the control sends for the odd bit of painting it does by itself.
pub fn color(hdc: HDC) -> LRESULT {
    STYLE.with_borrow(|s| {
        let Some(s) = s else { return LRESULT(0) };
        unsafe {
            SetTextColor(hdc, s.text);
            SetBkColor(hdc, s.back.colorref());
        }
        LRESULT(s.brush.0 as isize)
    })
}

/// Where the site's name is in an address, to make it stand out from the rest.
fn site(text: &[u16]) -> Option<(usize, usize)> {
    let s = String::from_utf16_lossy(text);
    let from = s.find("://").filter(|&i| i < 8 && !s.contains(' '))? + 3;
    let to = s[from..].find(['/', '?', '#']).map_or(s.len(), |i| from + i);
    let from = if s[from..to].starts_with("www.") { from + 4 } else { from };
    // Counted in letters of UTF-16. What comes before a site's name is plain ASCII.
    Some((from, from + s[from..to].encode_utf16().count()))
}

unsafe fn paint(edit: HWND, hdc: HDC, s: &Style) -> Option<()> {
    let mut rc = RECT::default();
    GetClientRect(edit, &mut rc).ok()?;
    let (width, height) = (rc.right, rc.bottom);
    if width <= 0 || height <= 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, ..Default::default() },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(Some(hdc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let mem = CreateCompatibleDC(Some(hdc));
    let old = (SelectObject(mem, bmp.into()), SelectObject(mem, s.font.into()));
    FillRect(mem, &rc, s.brush);
    SetBkMode(mem, TRANSPARENT);

    let text = units(edit);
    let (mut from, mut to) = (0u32, 0u32);
    SendMessageW(edit, EM_GETSEL, Some(WPARAM(&mut from as *mut _ as usize)), Some(LPARAM(&mut to as *mut _ as isize)));
    let (from, to) = (from as usize, (to as usize).min(text.len()));
    let start = if text.is_empty() { 0 } else { SendMessageW(edit, EM_POSFROMCHAR, Some(WPARAM(0)), Some(LPARAM(0))).0 as i16 as i32 };
    let at = |i: usize| {
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(mem, &text[..i.min(text.len())], &mut size);
        start + size.cx
    };
    // Writes the whole line in one colour, but only shows the part between two letters.
    let part = |from: usize, to: usize, ink: COLORREF, back: Option<HBRUSH>| {
        let area = RECT { left: at(from).max(0), top: 0, right: if to >= text.len() && back.is_none() { width } else { at(to).min(width) }, bottom: height };
        if area.right > area.left {
            if let Some(b) = back {
                FillRect(mem, &area, b);
            }
            let saved = SaveDC(mem);
            IntersectClipRect(mem, area.left, area.top, area.right, area.bottom);
            SetTextColor(mem, ink);
            let _ = TextOutW(mem, start, 0, &text);
            let _ = RestoreDC(mem, saved);
        }
    };
    let mut cut = (start < 0, false);
    if text.is_empty() {
        SetTextColor(mem, s.dim);
        let _ = TextOutW(mem, 0, 0, &s.hint);
    } else {
        let end = text.len();
        match site(&text) {
            Some((a, b)) => {
                part(0, a, s.dim, None);
                part(a, b, s.text, None);
                part(b, end, s.dim, None);
            }
            None => part(0, end, s.text, None),
        }
        if from < to {
            let brush = CreateSolidBrush(s.selection);
            part(from, to, s.text, Some(brush));
            let _ = DeleteObject(brush.into());
        }
        cut.1 = at(end) > width;
    }

    // Text that goes on past an edge fades out there.
    let _ = GdiFlush();
    let px = std::slice::from_raw_parts_mut(bits as *mut u8, (width * height * 4) as usize);
    let fade = (height * 5 / 4).min(width / 3).max(1);
    let back = [s.back.b, s.back.g, s.back.r];
    for (left, on) in [(true, cut.0), (false, cut.1)] {
        for i in (0..fade).filter(|_| on) {
            let x = if left { i } else { width - 1 - i };
            for y in 0..height {
                let p = &mut px[((y * width + x) * 4) as usize..][..3];
                for (v, b) in p.iter_mut().zip(back) {
                    *v = (b as i32 + (*v as i32 - b as i32) * i / fade) as u8;
                }
            }
        }
    }
    let _ = BitBlt(hdc, 0, 0, width, height, Some(mem), 0, 0, SRCCOPY);
    SelectObject(mem, old.1);
    SelectObject(mem, old.0);
    let _ = DeleteDC(mem);
    let _ = DeleteObject(bmp.into());
    Some(())
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            STYLE.with_borrow(|s| s.as_ref().and_then(|s| paint(hwnd, hdc, s)));
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        WM_PRINTCLIENT => {
            STYLE.with_borrow(|s| s.as_ref().and_then(|s| paint(hwnd, HDC(wp.0 as *mut _), s)));
            return LRESULT(0);
        }
        _ => {}
    }
    // The control paints on the spot when something changes. It's told not to, and then the
    // change is painted here.
    let changes = matches!(
        msg,
        SELECT_ALL | WM_CHAR | WM_KEYDOWN | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_TIMER | WM_SETTEXT | WM_CUT | WM_PASTE | WM_CLEAR | WM_UNDO | WM_IME_COMPOSITION | WM_IME_CHAR | EM_SETSEL | EM_REPLACESEL | EM_UNDO
    ) || (msg == WM_MOUSEMOVE && GetKeyState(VK_LBUTTON.0 as i32) < 0);
    if changes {
        DefWindowProcW(hwnd, WM_SETREDRAW, WPARAM(0), LPARAM(0));
    }
    let r = if msg == SELECT_ALL {
        select_back(hwnd);
        LRESULT(0)
    } else {
        DefSubclassProc(hwnd, msg, wp, lp)
    };
    if changes && IsWindow(Some(hwnd)).as_bool() {
        DefWindowProcW(hwnd, WM_SETREDRAW, WPARAM(1), LPARAM(0));
        if GetFocus() == hwnd {
            place_caret(hwnd);
        }
    }
    if changes || matches!(msg, WM_SETFOCUS | WM_KILLFOCUS | WM_CONTEXTMENU) {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    r
}

#[cfg(test)]
mod tests {
    #[test]
    fn words_go_one_at_a_time() {
        let start = |s: &str| super::word_start(&s.encode_utf16().collect::<Vec<_>>());
        assert_eq!(start("tree frogs"), 5);
        assert_eq!(start("tree frogs  "), 5);
        assert_eq!(start("https://"), 5);
        assert_eq!(start("ü🐸x"), 3);
        assert_eq!(start(""), 0);
    }

    #[test]
    fn the_site_stands_out() {
        let site = |s: &str| {
            let u: Vec<u16> = s.encode_utf16().collect();
            super::site(&u).map(|(a, b)| String::from_utf16_lossy(&u[a..b]))
        };
        assert_eq!(site("https://www.example.com/a?b#c").as_deref(), Some("example.com"));
        assert_eq!(site("http://localhost:8190").as_deref(), Some("localhost:8190"));
        assert_eq!(site("frog://settings").as_deref(), Some("settings"));
        assert_eq!(site("https://bücher.example/ü").as_deref(), Some("bücher.example"));
        assert_eq!(site("what does https:// mean"), None);
        assert_eq!(site("frogs"), None);
    }
}
