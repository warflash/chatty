//! The dictation shortcut: parsing `trigger` from config.toml, display
//! labels, and the shortcut recorder shared by both keyboard hooks.
//!
//! A trigger is either a chord (`ctrl+space`, `ctrl+alt+f9`, `f13`) whose
//! main key is swallowed, or a right-side modifier held alone
//! (`right_ctrl`, `right_alt`/`right_option`, `right_command`, `fn`), which
//! is observed but never swallowed.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const DEFAULT: &str = "ctrl+space";

pub const CTRL: u8 = 1;
pub const SHIFT: u8 = 2;
pub const ALT: u8 = 4;
/// Windows key / Command.
pub const META: u8 = 8;

const NONE: u16 = u16::MAX;

pub struct KeyDef {
    pub name: &'static str,
    label: &'static str,
    mac_label: &'static str,
    /// Windows virtual-key code.
    pub vk: u16,
    /// macOS virtual keycode (`NONE` when the key has no Mac equivalent).
    pub mac: u16,
    /// Usable without a modifier (keys nobody types text with).
    pub bare: bool,
}

const fn k(name: &'static str, label: &'static str, vk: u16, mac: u16, bare: bool) -> KeyDef {
    KeyDef { name, label, mac_label: label, vk, mac, bare }
}

const fn km(name: &'static str, label: &'static str, mac_label: &'static str, vk: u16, mac: u16, bare: bool) -> KeyDef {
    KeyDef { name, label, mac_label, vk, mac, bare }
}

pub static KEYS: &[KeyDef] = &[
    k("a", "A", 0x41, 0x00, false),
    k("b", "B", 0x42, 0x0B, false),
    k("c", "C", 0x43, 0x08, false),
    k("d", "D", 0x44, 0x02, false),
    k("e", "E", 0x45, 0x0E, false),
    k("f", "F", 0x46, 0x03, false),
    k("g", "G", 0x47, 0x05, false),
    k("h", "H", 0x48, 0x04, false),
    k("i", "I", 0x49, 0x22, false),
    k("j", "J", 0x4A, 0x26, false),
    k("k", "K", 0x4B, 0x28, false),
    k("l", "L", 0x4C, 0x25, false),
    k("m", "M", 0x4D, 0x2E, false),
    k("n", "N", 0x4E, 0x2D, false),
    k("o", "O", 0x4F, 0x1F, false),
    k("p", "P", 0x50, 0x23, false),
    k("q", "Q", 0x51, 0x0C, false),
    k("r", "R", 0x52, 0x0F, false),
    k("s", "S", 0x53, 0x01, false),
    k("t", "T", 0x54, 0x11, false),
    k("u", "U", 0x55, 0x20, false),
    k("v", "V", 0x56, 0x09, false),
    k("w", "W", 0x57, 0x0D, false),
    k("x", "X", 0x58, 0x07, false),
    k("y", "Y", 0x59, 0x10, false),
    k("z", "Z", 0x5A, 0x06, false),
    k("0", "0", 0x30, 0x1D, false),
    k("1", "1", 0x31, 0x12, false),
    k("2", "2", 0x32, 0x13, false),
    k("3", "3", 0x33, 0x14, false),
    k("4", "4", 0x34, 0x15, false),
    k("5", "5", 0x35, 0x17, false),
    k("6", "6", 0x36, 0x16, false),
    k("7", "7", 0x37, 0x1A, false),
    k("8", "8", 0x38, 0x1C, false),
    k("9", "9", 0x39, 0x19, false),
    k("f1", "F1", 0x70, 0x7A, true),
    k("f2", "F2", 0x71, 0x78, true),
    k("f3", "F3", 0x72, 0x63, true),
    k("f4", "F4", 0x73, 0x76, true),
    k("f5", "F5", 0x74, 0x60, true),
    k("f6", "F6", 0x75, 0x61, true),
    k("f7", "F7", 0x76, 0x62, true),
    k("f8", "F8", 0x77, 0x64, true),
    k("f9", "F9", 0x78, 0x65, true),
    k("f10", "F10", 0x79, 0x6D, true),
    k("f11", "F11", 0x7A, 0x67, true),
    k("f12", "F12", 0x7B, 0x6F, true),
    k("f13", "F13", 0x7C, 0x69, true),
    k("f14", "F14", 0x7D, 0x6B, true),
    k("f15", "F15", 0x7E, 0x71, true),
    k("f16", "F16", 0x7F, 0x6A, true),
    k("f17", "F17", 0x80, 0x40, true),
    k("f18", "F18", 0x81, 0x4F, true),
    k("f19", "F19", 0x82, 0x50, true),
    k("f20", "F20", 0x83, 0x5A, true),
    k("f21", "F21", 0x84, NONE, true),
    k("f22", "F22", 0x85, NONE, true),
    k("f23", "F23", 0x86, NONE, true),
    k("f24", "F24", 0x87, NONE, true),
    km("numpad_0", "Numpad 0", "keypad 0", 0x60, 0x52, true),
    km("numpad_1", "Numpad 1", "keypad 1", 0x61, 0x53, true),
    km("numpad_2", "Numpad 2", "keypad 2", 0x62, 0x54, true),
    km("numpad_3", "Numpad 3", "keypad 3", 0x63, 0x55, true),
    km("numpad_4", "Numpad 4", "keypad 4", 0x64, 0x56, true),
    km("numpad_5", "Numpad 5", "keypad 5", 0x65, 0x57, true),
    km("numpad_6", "Numpad 6", "keypad 6", 0x66, 0x58, true),
    km("numpad_7", "Numpad 7", "keypad 7", 0x67, 0x59, true),
    km("numpad_8", "Numpad 8", "keypad 8", 0x68, 0x5B, true),
    km("numpad_9", "Numpad 9", "keypad 9", 0x69, 0x5C, true),
    km("numpad_multiply", "Numpad *", "keypad *", 0x6A, 0x43, true),
    km("numpad_add", "Numpad +", "keypad +", 0x6B, 0x45, true),
    km("numpad_subtract", "Numpad -", "keypad -", 0x6D, 0x4E, true),
    km("numpad_decimal", "Numpad .", "keypad .", 0x6E, 0x41, true),
    km("numpad_divide", "Numpad /", "keypad /", 0x6F, 0x4B, true),
    k("space", "Space", 0x20, 0x31, false),
    k("tab", "Tab", 0x09, 0x30, false),
    km("enter", "Enter", "Return", 0x0D, 0x24, false),
    km("backspace", "Backspace", "Delete", 0x08, 0x33, false),
    km("insert", "Insert", "Help", 0x2D, 0x72, true),
    km("delete", "Delete", "Forward Delete", 0x2E, 0x75, false),
    k("home", "Home", 0x24, 0x73, false),
    k("end", "End", 0x23, 0x77, false),
    k("page_up", "Page Up", 0x21, 0x74, false),
    k("page_down", "Page Down", 0x22, 0x79, false),
    k("left", "Left", 0x25, 0x7B, false),
    k("up", "Up", 0x26, 0x7E, false),
    k("right", "Right", 0x27, 0x7C, false),
    k("down", "Down", 0x28, 0x7D, false),
    k("pause", "Pause", 0x13, NONE, true),
    k("scroll_lock", "Scroll Lock", 0x91, NONE, true),
    k("caps_lock", "Caps Lock", 0x14, NONE, true),
    k("menu", "Menu", 0x5D, NONE, true),
    k("semicolon", ";", 0xBA, 0x29, false),
    k("equal", "=", 0xBB, 0x18, false),
    k("comma", ",", 0xBC, 0x2B, false),
    k("minus", "-", 0xBD, 0x1B, false),
    k("period", ".", 0xBE, 0x2F, false),
    k("slash", "/", 0xBF, 0x2C, false),
    k("grave", "`", 0xC0, 0x32, false),
    k("left_bracket", "[", 0xDB, 0x21, false),
    k("backslash", "\\", 0xDC, 0x2A, false),
    k("right_bracket", "]", 0xDD, 0x1E, false),
    k("quote", "'", 0xDE, 0x27, false),
];

impl KeyDef {
    fn code(&self) -> u16 {
        if cfg!(target_os = "macos") { self.mac } else { self.vk }
    }
    fn label(&self) -> &'static str {
        if cfg!(target_os = "macos") { self.mac_label } else { self.label }
    }
}

/// The key on this platform with this code (Windows VK, macOS keycode).
pub fn key_by_code(code: u16) -> Option<&'static KeyDef> {
    KEYS.iter().find(|k| k.code() == code && code != NONE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Solo {
    RightCtrl,
    RightShift,
    RightAlt,
    RightMeta,
    /// macOS only: the fn (Globe) key.
    Fn,
}

impl Solo {
    fn name(self) -> &'static str {
        match (self, cfg!(target_os = "macos")) {
            (Solo::RightCtrl, _) => "right_ctrl",
            (Solo::RightShift, _) => "right_shift",
            (Solo::RightAlt, false) => "right_alt",
            (Solo::RightAlt, true) => "right_option",
            (Solo::RightMeta, false) => "right_win",
            (Solo::RightMeta, true) => "right_command",
            (Solo::Fn, _) => "fn",
        }
    }

    fn label(self) -> &'static str {
        match (self, cfg!(target_os = "macos")) {
            (Solo::RightCtrl, false) => "Right Ctrl",
            (Solo::RightCtrl, true) => "Right Control",
            (Solo::RightShift, _) => "Right Shift",
            (Solo::RightAlt, false) => "Right Alt",
            (Solo::RightAlt, true) => "Right Option",
            (Solo::RightMeta, false) => "Right Win",
            (Solo::RightMeta, true) => "Right Command",
            (Solo::Fn, _) => "fn (Globe)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Modifiers (exactly these) + a key. The key is swallowed.
    Chord { mods: u8, key: &'static KeyDef },
    /// A modifier held alone, observed but never swallowed.
    Solo(Solo),
}

impl std::fmt::Debug for KeyDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

impl PartialEq for KeyDef {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl Eq for KeyDef {}

fn mod_bit(token: &str) -> Option<u8> {
    Some(match token {
        "ctrl" | "control" => CTRL,
        "shift" => SHIFT,
        "alt" | "option" | "opt" => ALT,
        "win" | "cmd" | "command" | "meta" | "super" => META,
        _ => return None,
    })
}

impl Trigger {
    /// Parses a config spec. `None` when it is malformed or names a key this
    /// platform doesn't have.
    pub fn parse(spec: &str) -> Option<Trigger> {
        let spec = spec.trim().to_ascii_lowercase().replace(' ', "");
        let solo = match spec.as_str() {
            "right_ctrl" | "right_control" => Some(Solo::RightCtrl),
            "right_shift" => Some(Solo::RightShift),
            "right_alt" | "right_option" => Some(Solo::RightAlt),
            "right_win" | "right_command" | "right_cmd" => Some(Solo::RightMeta),
            "fn" if cfg!(target_os = "macos") => Some(Solo::Fn),
            _ => None,
        };
        if let Some(s) = solo {
            return Some(Trigger::Solo(s));
        }
        let mut tokens: Vec<&str> = spec.split('+').collect();
        let key_name = tokens.pop()?;
        let mut mods = 0;
        for t in tokens {
            mods |= mod_bit(t)?;
        }
        let key = KEYS.iter().find(|k| k.name == key_name && k.code() != NONE)?;
        if mods == 0 && !key.bare {
            return None;
        }
        Some(Trigger::Chord { mods, key })
    }

    /// The configured trigger, falling back to the default.
    pub fn from_config(spec: &str) -> Trigger {
        Trigger::parse(spec).unwrap_or_else(|| {
            if !spec.trim().is_empty() {
                log::warn!("unknown trigger {spec:?}; using {DEFAULT}");
            }
            Trigger::parse(DEFAULT).expect("default trigger")
        })
    }

    pub fn spec(&self) -> String {
        match self {
            Trigger::Solo(s) => s.name().into(),
            Trigger::Chord { mods, key } => {
                let mut parts: Vec<&str> = Vec::new();
                let meta = if cfg!(target_os = "macos") { "cmd" } else { "win" };
                for (bit, name) in [(CTRL, "ctrl"), (ALT, "alt"), (SHIFT, "shift"), (META, meta)] {
                    if mods & bit != 0 {
                        parts.push(name);
                    }
                }
                parts.push(key.name);
                parts.join("+")
            }
        }
    }

    /// "Ctrl + Space", "Right Option".
    pub fn label(&self) -> String {
        match self {
            Trigger::Solo(s) => s.label().into(),
            Trigger::Chord { mods, key } => {
                let mut parts = mod_labels(*mods);
                parts.push(key.label());
                parts.join(" + ")
            }
        }
    }
}

fn mod_labels(mods: u8) -> Vec<&'static str> {
    let mac = cfg!(target_os = "macos");
    let mut parts = Vec::new();
    for (bit, win, mac_name) in [(CTRL, "Ctrl", "Control"), (ALT, "Alt", "Option"), (SHIFT, "Shift", "Shift"), (META, "Win", "Command")] {
        if mods & bit != 0 {
            parts.push(if mac { mac_name } else { win });
        }
    }
    parts
}

/// The label for a config spec (falls back like `from_config`).
pub fn label(spec: &str) -> String {
    Trigger::from_config(spec).label()
}

// --------------------------------------------------------------- recorder --

/// Shortcut recorder state, read by the settings page every frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    Off,
    /// Waiting for a shortcut. `held` names the modifiers down right now;
    /// `note` explains why the last attempt was not taken.
    Waiting { held: String, note: Option<&'static str> },
    /// A new spec, taken by `capture_take`.
    Done(String),
}

/// Fast check for the hooks.
pub static CAPTURING: AtomicBool = AtomicBool::new(false);
static CAPTURE: Mutex<(Capture, Option<Instant>)> = Mutex::new((Capture::Off, None));
/// The recorder gives up on its own, so a forgotten one never keeps
/// swallowing keys.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(15);

pub fn capture_begin() {
    *CAPTURE.lock().unwrap() = (Capture::Waiting { held: String::new(), note: None }, Some(Instant::now()));
    CAPTURING.store(true, Ordering::Release);
}

pub fn capture_cancel() {
    CAPTURING.store(false, Ordering::Release);
    let mut c = CAPTURE.lock().unwrap();
    if matches!(c.0, Capture::Waiting { .. }) {
        *c = (Capture::Off, None);
    }
}

/// The current state; a finished capture is returned once and then reset.
pub fn capture_take() -> Capture {
    let mut c = CAPTURE.lock().unwrap();
    if matches!(c.0, Capture::Waiting { .. }) && c.1.is_some_and(|t| t.elapsed() > CAPTURE_TIMEOUT) {
        CAPTURING.store(false, Ordering::Release);
        *c = (Capture::Off, None);
    }
    match &c.0 {
        Capture::Done(_) => std::mem::replace(&mut *c, (Capture::Off, None)).0,
        other => other.clone(),
    }
}

/// For the hooks: true while recording a shortcut (and not timed out).
pub fn capturing() -> bool {
    if !CAPTURING.load(Ordering::Acquire) {
        return false;
    }
    let c = CAPTURE.lock().unwrap();
    if c.1.is_some_and(|t| t.elapsed() > CAPTURE_TIMEOUT) {
        CAPTURING.store(false, Ordering::Release);
        return false;
    }
    true
}

/// For the hooks: modifiers currently held while recording.
pub fn capture_held(mods: u8) {
    let mut c = CAPTURE.lock().unwrap();
    if let Capture::Waiting { held, .. } = &mut c.0 {
        let new = mod_labels(mods).join(" + ");
        if *held != new {
            *held = new;
            drop(c);
            crate::ui::notify();
        }
    }
}

/// For the hooks: a key that cannot be a trigger on its own was pressed.
pub fn capture_note(note: &'static str) {
    let mut c = CAPTURE.lock().unwrap();
    if let Capture::Waiting { note: n, .. } = &mut c.0 {
        *n = Some(note);
        drop(c);
        crate::ui::notify();
    }
}

/// For the hooks: a key was pressed while recording. Returns whether it
/// completed the recording (Escape cancels it).
pub fn capture_key(mods: u8, code: u16, escape: bool) -> bool {
    if escape && mods == 0 {
        capture_cancel();
        crate::ui::notify();
        return true;
    }
    let Some(key) = key_by_code(code) else {
        capture_note("That key can't be used; try another");
        return false;
    };
    if mods == 0 && !key.bare {
        capture_note("Add Ctrl, Alt, Shift or a modifier to that key");
        return false;
    }
    capture_finish(Trigger::Chord { mods, key });
    true
}

/// For the hooks: a modifier was pressed and released with nothing else.
pub fn capture_solo(solo: Option<Solo>) {
    match solo {
        Some(s) => capture_finish(Trigger::Solo(s)),
        None => capture_note("Only right-side modifiers work alone"),
    }
}

fn capture_finish(t: Trigger) {
    CAPTURING.store(false, Ordering::Release);
    let mut c = CAPTURE.lock().unwrap();
    if matches!(c.0, Capture::Waiting { .. }) {
        *c = (Capture::Done(t.spec()), None);
    }
    drop(c);
    log::info!("recorded trigger {}", t.spec());
    crate::ui::notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chords_and_solos() {
        let t = Trigger::parse("ctrl+space").unwrap();
        assert_eq!(t, Trigger::Chord { mods: CTRL, key: KEYS.iter().find(|k| k.name == "space").unwrap() });
        assert_eq!(t.spec(), "ctrl+space");
        assert_eq!(Trigger::parse("Shift + Ctrl + F9").unwrap().spec(), "ctrl+shift+f9");
        assert_eq!(Trigger::parse("right_option"), Some(Trigger::Solo(Solo::RightAlt)));
        assert_eq!(Trigger::parse("right_alt"), Some(Trigger::Solo(Solo::RightAlt)));
        assert_eq!(Trigger::parse("ctrl+numpad_divide").unwrap().spec(), "ctrl+numpad_divide");
        assert_eq!(Trigger::parse("f13").unwrap().spec(), "f13");
    }

    #[test]
    fn rejects_bad_specs() {
        assert_eq!(Trigger::parse("space"), None, "typing keys need a modifier");
        assert_eq!(Trigger::parse("ctrl+nope"), None);
        assert_eq!(Trigger::parse("hyper+a"), None);
        assert_eq!(Trigger::parse(""), None);
        assert_eq!(Trigger::from_config("garbage").spec(), DEFAULT);
    }

    #[test]
    fn spec_round_trips() {
        for k in KEYS.iter().filter(|k| k.code() != NONE) {
            let t = Trigger::Chord { mods: CTRL | ALT, key: k };
            assert_eq!(Trigger::parse(&t.spec()), Some(t), "{}", k.name);
        }
    }

    #[test]
    fn labels() {
        if cfg!(windows) {
            assert_eq!(label("ctrl+space"), "Ctrl + Space");
            assert_eq!(label("ctrl+numpad_divide"), "Ctrl + Numpad /");
            assert_eq!(label("right_ctrl"), "Right Ctrl");
        }
    }
}
