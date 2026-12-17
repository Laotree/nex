//! Keys and the mouse, encoded for programs by libghostty: legacy xterm
//! sequences or the Kitty keyboard protocol, whichever the program asked
//! for, and every mouse report format.
//!
//! Text (letters, digits, punctuation, what an input method commits) comes
//! through the terminal's hidden input; the keys here are bound while the
//! terminal has the keyboard. Off Apple platforms Ctrl+Shift belongs to the
//! app (its shortcuts are Ctrl+Shift+…, as other terminals' are), so a
//! program never sees those.

use nex_core::emu::ghostty_vt::Terminal;
use nex_core::emu::ghostty_vt::key::{self, Action, Key, Mods};
use nex_core::emu::ghostty_vt::mouse;

/// A bound keystroke and the key it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Binding {
    pub key: Key,
    pub mods: Mods,
    /// The character the key types without modifiers (for Ctrl/Alt
    /// combinations of printable keys).
    pub codepoint: Option<char>,
}

fn mods_of(prefix: &str) -> Mods {
    let mut m = Mods::empty();
    for part in prefix.split('+') {
        match part {
            "ctrl" => m |= Mods::CTRL,
            "shift" => m |= Mods::SHIFT,
            "alt" => m |= Mods::ALT,
            "cmd" => m |= Mods::SUPER,
            _ => {}
        }
    }
    m
}

fn letter_key(c: char) -> Key {
    use Key::*;
    const LETTERS: [Key; 26] = [A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z];
    LETTERS[(c as u8 - b'a') as usize]
}

fn digit_key(c: char) -> Key {
    use Key::*;
    const DIGITS: [Key; 10] = [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9];
    DIGITS[(c as u8 - b'0') as usize]
}

/// Every bound keystroke (in `nsh/keymap`'s spelling) and its key.
/// On Apple platforms `option_as_alt` controls whether Option + printable
/// keys send Alt (ESC + key) or stay unbound so macOS types special keys.
pub fn bindings(apple: bool, option_as_alt: bool) -> Vec<(String, Binding)> {
    let mut out: Vec<(String, Binding)> = Vec::new();
    let mut add = |stroke: String, key: Key, codepoint: Option<char>| {
        let (prefix, _) = stroke.rsplit_once('+').unwrap_or(("", &stroke));
        let mods = mods_of(prefix);
        out.push((stroke, Binding { key, mods, codepoint }));
    };
    let named: [(&str, Key); 14] = [
        ("enter", Key::Enter),
        ("backspace", Key::Backspace),
        ("tab", Key::Tab),
        ("escape", Key::Escape),
        ("up", Key::ArrowUp),
        ("down", Key::ArrowDown),
        ("left", Key::ArrowLeft),
        ("right", Key::ArrowRight),
        ("home", Key::Home),
        ("end", Key::End),
        ("insert", Key::Insert),
        ("delete", Key::Delete),
        ("pageup", Key::PageUp),
        ("pagedown", Key::PageDown),
    ];
    let function: [Key; 12] = [Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12];
    let prefixes = ["", "shift+", "alt+", "shift+alt+", "ctrl+", "ctrl+shift+", "ctrl+alt+", "ctrl+shift+alt+"];
    for prefix in prefixes {
        // Ctrl+Shift belongs to the app off Apple platforms.
        if !apple && prefix.starts_with("ctrl+shift+") {
            continue;
        }
        for (name, key) in named {
            // Shift+PageUp/Down scroll the scrollback; Alt+Arrows move
            // between panes' words in readline (sent as the encoder does).
            if prefix == "shift+" && (name == "pageup" || name == "pagedown") {
                continue;
            }
            add(format!("{prefix}{name}"), key, None);
        }
        for (i, key) in function.iter().enumerate() {
            let n = i + 1;
            // F11 is full screen and F10 the menu bar off Apple platforms.
            if !apple && prefix.is_empty() && (n == 10 || n == 11) {
                continue;
            }
            add(format!("{prefix}f{n}"), *key, None);
        }
    }
    let bind_alt_printable = !apple || option_as_alt;
    for c in 'a'..='z' {
        add(format!("ctrl+{c}"), letter_key(c), Some(c));
        add(format!("ctrl+alt+{c}"), letter_key(c), Some(c));
        if bind_alt_printable {
            add(format!("alt+{c}"), letter_key(c), Some(c));
        }
    }
    for c in '0'..='9' {
        if bind_alt_printable {
            add(format!("alt+{c}"), digit_key(c), Some(c));
        }
    }
    let punct: [(&str, Key, char); 8] = [
        ("[", Key::BracketLeft, '['),
        ("]", Key::BracketRight, ']'),
        ("\\", Key::Backslash, '\\'),
        ("/", Key::Slash, '/'),
        (".", Key::Period, '.'),
        (",", Key::Comma, ','),
        ("-", Key::Minus, '-'),
        ("=", Key::Equal, '='),
    ];
    for (name, key, c) in punct {
        add(format!("ctrl+{name}"), key, Some(c));
        if bind_alt_printable {
            add(format!("alt+{name}"), key, Some(c));
        }
    }
    add("ctrl+space".into(), Key::Space, Some(' '));
    if apple {
        // Command's line editing, as macOS terminals send it.
        add("cmd+backspace".into(), Key::Backspace, None);
        add("cmd+left".into(), Key::ArrowLeft, None);
        add("cmd+right".into(), Key::ArrowRight, None);
    }
    out
}

/// The bytes `b` sends to the program in `term`'s current modes.
pub fn encode(encoder: &mut key::Encoder, term: &Terminal, b: &Binding) -> Vec<u8> {
    // Command's line editing keys send what Ghostty sends on macOS.
    if b.mods.contains(Mods::SUPER) {
        return match b.key {
            Key::Backspace => b"\x15".to_vec(),
            Key::ArrowLeft => b"\x01".to_vec(),
            Key::ArrowRight => b"\x05".to_vec(),
            _ => Vec::new(),
        };
    }
    encoder.set_options_from_terminal(term);
    // That turns Option back into a compose key on macOS, which sends nothing
    // here: what is bound with Alt means Alt (composing strokes aren't bound).
    encoder.set_macos_option_as_alt(key::OptionAsAlt::True);
    let Ok(mut ev) = key::Event::new() else { return Vec::new() };
    ev.set_action(Action::Press).set_key(b.key).set_mods(b.mods);
    if let Some(c) = b.codepoint {
        ev.set_unshifted_codepoint(c);
        if !b.mods.intersects(Mods::CTRL | Mods::ALT) {
            ev.set_utf8(Some(c.to_string()));
        }
    }
    let mut out = Vec::new();
    let _ = encoder.encode_to_vec(&ev, &mut out);
    out
}

/// Geometry the mouse encoder turns pointer points into cells with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouseGeometry {
    pub width: f32,
    pub height: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub pad_x: f32,
    pub pad_y: f32,
}

/// libghostty measures in whole-point cells, and ours are as wide as the
/// font's advance (7.8 pt, say): taken as they are, a point far along a row
/// would fall a cell or two short. A cell's size as libghostty gets it.
pub fn whole_cell(cell: f32) -> f32 {
    cell.round().max(1.0)
}

/// A point along an axis, in `whole_cell`s: it stays in the cell it is over,
/// and as far across it. The padding before the cells keeps its size.
pub fn in_whole_cells(v: f32, pad: f32, cell: f32) -> f32 {
    let along = v - pad;
    if along <= 0.0 { v } else { pad.floor() + along * whole_cell(cell) / cell }
}

/// A mouse report for a program that tracks the mouse, `None` when it does
/// not want this one.
pub fn mouse_report(
    encoder: &mut mouse::Encoder,
    term: &Terminal,
    geom: MouseGeometry,
    action: mouse::Action,
    button: Option<mouse::Button>,
    mods: Mods,
    x: f32,
    y: f32,
) -> Option<Vec<u8>> {
    if !term.is_mouse_tracking().unwrap_or(false) {
        return None;
    }
    encoder.set_options_from_terminal(term);
    encoder.set_size(mouse::EncoderSize {
        screen_width: in_whole_cells(geom.width, geom.pad_x, geom.cell_w).ceil().max(1.0) as u32,
        screen_height: in_whole_cells(geom.height, geom.pad_y, geom.cell_h).ceil().max(1.0) as u32,
        cell_width: whole_cell(geom.cell_w) as u32,
        cell_height: whole_cell(geom.cell_h) as u32,
        padding_top: geom.pad_y as u32,
        padding_bottom: geom.pad_y as u32,
        padding_left: geom.pad_x as u32,
        padding_right: geom.pad_x as u32,
    });
    let mut ev = mouse::Event::new().ok()?;
    let (x, y) = (in_whole_cells(x, geom.pad_x, geom.cell_w), in_whole_cells(y, geom.pad_y, geom.cell_h));
    ev.set_action(action).set_button(button).set_mods(mods).set_position(mouse::Position { x, y });
    let mut out = Vec::new();
    encoder.encode_to_vec(&ev, &mut out).ok()?;
    (!out.is_empty()).then_some(out)
}

/// Whether the current macOS keyboard layout is a U.S. / ASCII layout
/// (where Option is not needed to type `@`, `{`, `}`, `|`, etc.).
///
/// Reads `com.apple.HIToolbox`'s `AppleCurrentKeyboardLayoutInputSourceID`
/// through `CFPreferences` (thread-safe) rather than Carbon's `TIS*` APIs,
/// which assert the macOS main queue (`SIGTRAP` on `nsh-engine`).
#[cfg(target_os = "macos")]
pub fn macos_us_keyboard_layout() -> bool {
    use std::ffi::{c_char, c_void};
    type CFIndex = isize;
    const UTF8: u32 = 0x0800_0100;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: u32,
            is_external: u8,
        ) -> *const c_void;
        fn CFPreferencesCopyAppValue(key: *const c_void, app_id: *const c_void) -> *const c_void;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFStringGetLength(string: *const c_void) -> CFIndex;
        fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
        fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: CFIndex, encoding: u32) -> u8;
        fn CFRelease(cf: *const c_void);
    }
    const KEY: &[u8] = b"AppleCurrentKeyboardLayoutInputSourceID";
    const APP: &[u8] = b"com.apple.HIToolbox";
    // SAFETY: CoreFoundation strings and preference values created/copied here
    // are checked for null and released before returning; `CFPreferences` is
    // safe to call from any thread.
    unsafe {
        let key = CFStringCreateWithBytes(std::ptr::null(), KEY.as_ptr(), KEY.len() as CFIndex, UTF8, 0);
        let app = CFStringCreateWithBytes(std::ptr::null(), APP.as_ptr(), APP.len() as CFIndex, UTF8, 0);
        if key.is_null() || app.is_null() {
            if !key.is_null() {
                CFRelease(key);
            }
            if !app.is_null() {
                CFRelease(app);
            }
            return true;
        }
        let val = CFPreferencesCopyAppValue(key, app);
        CFRelease(key);
        CFRelease(app);
        if val.is_null() {
            return true;
        }
        let is_us = if CFGetTypeID(val) == CFStringGetTypeID() {
            let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(val), UTF8) + 1;
            let mut buf = vec![0u8; size.max(1) as usize];
            if CFStringGetCString(val, buf.as_mut_ptr().cast(), size, UTF8) != 0 {
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                let name = String::from_utf8_lossy(&buf[..end]);
                is_us_layout_id(&name)
            } else {
                true
            }
        } else {
            true
        };
        CFRelease(val);
        is_us
    }
}

#[cfg(not(target_os = "macos"))]
pub fn macos_us_keyboard_layout() -> bool {
    true
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn is_us_layout_id(id: &str) -> bool {
    matches!(
        id,
        "com.apple.keylayout.US"
            | "com.apple.keylayout.ABC"
            | "com.apple.keylayout.USExtended"
            | "com.apple.keylayout.Dvorak"
            | "com.apple.keylayout.Colemak"
            | "com.apple.keylayout.PinyinKeyboard"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nex_core::emu::Emulator;
    use nex_core::emu::ghostty_vt::terminal::Mode;

    fn sends(apple: bool, option_as_alt: bool, stroke: &str, e: &Emulator) -> Option<Vec<u8>> {
        let mut enc = key::Encoder::new().unwrap();
        bindings(apple, option_as_alt).into_iter().find(|(k, _)| k == stroke).map(|(_, b)| encode(&mut enc, e.terminal(), &b))
    }

    #[test]
    fn keys_send_what_xterm_sends() {
        let mut e = Emulator::new(80, 24, 10);
        assert_eq!(sends(false, false, "up", &e).unwrap(), b"\x1b[A");
        assert_eq!(sends(false, false, "ctrl+left", &e).unwrap(), b"\x1b[1;5D");
        assert_eq!(sends(false, false, "ctrl+c", &e).unwrap(), b"\x03");
        assert_eq!(sends(false, false, "alt+b", &e).unwrap(), b"\x1bb");
        assert_eq!(sends(true, true, "alt+b", &e).unwrap(), b"\x1bb");
        assert_eq!(sends(true, false, "alt+b", &e), None);
        assert_eq!(sends(false, false, "enter", &e).unwrap(), b"\r");
        assert_eq!(sends(false, false, "backspace", &e).unwrap(), b"\x7f");
        assert_eq!(sends(false, false, "ctrl+shift+left", &e), None, "the app's");
        assert_eq!(sends(true, false, "cmd+left", &e).unwrap(), b"\x01");
        // Application cursor mode.
        e.feed(b"\x1b[?1h");
        assert!(e.mode(Mode::DECCKM));
        assert_eq!(sends(false, false, "up", &e).unwrap(), b"\x1bOA");
    }

    #[test]
    fn kitty_keyboard_protocol_when_asked() {
        let mut e = Emulator::new(80, 24, 10);
        // Disambiguate escape codes.
        e.feed(b"\x1b[>1u");
        assert_eq!(sends(false, false, "escape", &e).unwrap(), b"\x1b[27u");
    }

    #[test]
    fn no_key_is_bound_twice() {
        for apple in [true, false] {
            for opt_alt in [true, false] {
                let mut seen = std::collections::HashSet::new();
                for (k, _) in bindings(apple, opt_alt) {
                    assert!(seen.insert(k.clone()), "{k} twice");
                }
            }
        }
    }

    #[test]
    fn us_layout_detection() {
        assert!(is_us_layout_id("com.apple.keylayout.US"));
        assert!(is_us_layout_id("com.apple.keylayout.ABC"));
        assert!(is_us_layout_id("com.apple.keylayout.PinyinKeyboard"));
        assert!(!is_us_layout_id("com.apple.keylayout.German"));
        // Must be safe off the macOS main thread (nsh-engine runs on a worker thread).
        let _ = std::thread::spawn(macos_us_keyboard_layout).join().unwrap();
    }

    #[test]
    fn mouse_reports_follow_the_program() {
        let mut e = Emulator::new(80, 24, 10);
        let mut enc = mouse::Encoder::new().unwrap();
        let g = MouseGeometry { width: 800.0, height: 480.0, cell_w: 10.0, cell_h: 20.0, pad_x: 0.0, pad_y: 0.0 };
        assert!(mouse_report(&mut enc, e.terminal(), g, mouse::Action::Press, Some(mouse::Button::Left), Mods::empty(), 45.0, 25.0).is_none());
        e.feed(b"\x1b[?1000h\x1b[?1006h");
        let r = mouse_report(&mut enc, e.terminal(), g, mouse::Action::Press, Some(mouse::Button::Left), Mods::empty(), 45.0, 25.0).unwrap();
        assert_eq!(r, b"\x1b[<0;5;2M");
        // A cell is as wide as the font's advance, seldom whole: the last
        // column is still the last, from its left edge to its right.
        for (cell_w, pad_x) in [(7.8, 12.0), (8.4, 12.0), (7.22, 0.0), (6.5, 7.5)] {
            let g = MouseGeometry { width: 80.0 * cell_w + 2.0 * pad_x, cell_w, pad_x, ..g };
            for across in [0.1, 0.5, 0.9] {
                let x = pad_x + (79.0 + across) * cell_w;
                let r = mouse_report(&mut enc, e.terminal(), g, mouse::Action::Press, Some(mouse::Button::Left), Mods::empty(), x, 25.0).unwrap();
                assert_eq!(r, b"\x1b[<0;80;2M", "{cell_w} {across}");
            }
        }
    }
}
