//! `WH_KEYBOARD_LL` hook on its own thread. The callback only classifies the
//! key, flips an atomic, enqueues an event and returns.
//!
//! The trigger (`trigger::Trigger`) is a chord, whose main key is swallowed
//! so apps never see it, or a right-side modifier held alone, which is
//! observed but never swallowed: pressing any other key while it is held
//! makes it a normal modifier again (`Input::Abort`). While recording,
//! Escape is swallowed too. Injected input (ours included) passes through
//! untouched.
//!
//! While the settings page records a new shortcut, every non-modifier key
//! is swallowed and the first acceptable chord (or a right-side modifier
//! pressed and released alone) becomes the trigger.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    SetWindowsHookExW, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::coordinator::Input;
use crate::trigger::{self, ALT, CTRL, META, SHIFT, Solo, Trigger};

#[derive(Debug, Clone, Copy)]
pub struct KeyEvent {
    pub input: Input,
    pub at: Instant,
}

const VK_ESCAPE: u16 = 0x1B;

/// Sided modifier keys: (vk, bit in `MODS`, logical modifier, solo trigger).
const MODIFIERS: [(u16, u8, u8, Option<Solo>); 8] = [
    (0xA2, 0x01, CTRL, None),                    // VK_LCONTROL
    (0xA3, 0x02, CTRL, Some(Solo::RightCtrl)),   // VK_RCONTROL
    (0xA0, 0x04, SHIFT, None),                   // VK_LSHIFT
    (0xA1, 0x08, SHIFT, Some(Solo::RightShift)), // VK_RSHIFT
    (0xA4, 0x10, ALT, None),                     // VK_LMENU
    (0xA5, 0x20, ALT, Some(Solo::RightAlt)),     // VK_RMENU
    (0x5B, 0x40, META, None),                    // VK_LWIN
    (0x5C, 0x80, META, Some(Solo::RightMeta)),   // VK_RWIN
];

/// Unsided codes (injected input may use them) map to the left key.
fn modifier(vk: u16) -> Option<(u16, u8, u8, Option<Solo>)> {
    let vk = match vk {
        0x11 => 0xA2,
        0x10 => 0xA0,
        0x12 => 0xA4,
        v => v,
    };
    MODIFIERS.iter().copied().find(|m| m.0 == vk)
}

fn solo_vk(s: Solo) -> u16 {
    MODIFIERS.iter().find(|m| m.3 == Some(s)).map_or(0, |m| m.0)
}

/// Sided modifiers currently down (bits from `MODIFIERS`).
static MODS: AtomicU8 = AtomicU8::new(0);

/// The trigger, packed: bit 31 = solo (low 16 bits: the modifier's vk),
/// else bits 16..24 = modifiers, low 16 bits = the key's vk.
static SPEC: AtomicU32 = AtomicU32::new(0);
const SOLO_FLAG: u32 = 1 << 31;

static TRIGGER: AtomicBool = AtomicBool::new(false);
/// A solo-modifier trigger turned into a plain modifier by another key.
static ABORTED: AtomicBool = AtomicBool::new(false);
static ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);
/// Set by the coordinator while armed or recording.
pub static ESCAPE_WANTED: AtomicBool = AtomicBool::new(false);
static TX: OnceLock<Sender<KeyEvent>> = OnceLock::new();
/// `CHATTY_ACCEPT_INJECTED=1`: treat synthesized trigger keys as real (for
/// end-to-end tests). Ctrl+V and Enter that chatty sends itself still pass.
static ACCEPT_INJECTED: AtomicBool = AtomicBool::new(false);

// Shortcut recorder state (hook thread only).
static CAP_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Sided modifiers pressed since all modifiers were last up.
static CAP_SEEN: AtomicU8 = AtomicU8::new(0);
/// A non-modifier key was pressed since all modifiers were last up.
static CAP_KEY: AtomicBool = AtomicBool::new(false);
/// The recorded key, whose key-up is swallowed after recording ends.
static CAP_SWALLOW_UP: AtomicU16 = AtomicU16::new(0);

fn logical(sided: u8) -> u8 {
    MODIFIERS.iter().filter(|m| sided & m.1 != 0).fold(0, |acc, m| acc | m.2)
}

fn async_down(vk: u16) -> bool {
    let state = unsafe { GetAsyncKeyState(vk as i32) };
    state < 0
}

/// Drops modifiers whose key-up we missed (e.g. across the secure desktop).
fn resync_mods() -> u8 {
    let mut m = MODS.load(Ordering::Relaxed);
    for (vk, bit, _, _) in MODIFIERS {
        if m & bit != 0 && !async_down(vk) {
            m &= !bit;
        }
    }
    MODS.store(m, Ordering::Relaxed);
    m
}

/// Applies the `trigger` config value.
pub fn set_trigger(spec: &str) {
    let t = Trigger::from_config(spec);
    let packed = match t {
        Trigger::Solo(s) => SOLO_FLAG | solo_vk(s) as u32,
        Trigger::Chord { mods, key } => ((mods as u32) << 16) | key.vk as u32,
    };
    if SPEC.swap(packed, Ordering::Relaxed) != packed {
        log::info!("trigger: {}", t.label());
        ABORTED.store(false, Ordering::Relaxed);
        if TRIGGER.swap(false, Ordering::Relaxed) {
            send(Input::Release);
        }
    }
}

/// True while any trigger key is physically down.
pub fn trigger_keys_down() -> bool {
    let spec = SPEC.load(Ordering::Relaxed);
    if spec & SOLO_FLAG != 0 {
        return async_down(spec as u16);
    }
    let mods = (spec >> 16) as u8;
    // The physical state for modifiers: a missed key-up must not block
    // pasting forever. The swallowed main key never reaches the async state.
    let mods_down = MODIFIERS.iter().any(|&(vk, _, m, _)| mods & m != 0 && async_down(vk));
    mods_down || TRIGGER.load(Ordering::Relaxed)
}

fn send(input: Input) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(KeyEvent { input, at: Instant::now() });
    }
}

const SWALLOW: LRESULT = LRESULT(1);

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if kb.dwExtraInfo != crate::input::OUR_INPUT {
            let injected = kb.flags.0 & LLKHF_INJECTED.0 != 0;
            let msg = wparam.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            let vk = kb.vkCode as u16;
            // Modifiers from any source count (a remapped Caps Lock is a
            // real Ctrl); trigger keys only when physical.
            if let Some((_, bit, _, _)) = modifier(vk) {
                if down {
                    MODS.fetch_or(bit, Ordering::Relaxed);
                } else if up {
                    MODS.fetch_and(!bit, Ordering::Relaxed);
                }
            }
            if (!injected || ACCEPT_INJECTED.load(Ordering::Relaxed))
                && let Some(r) = handle(vk, down, up)
            {
                return r;
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// `Some(SWALLOW)` to hide the key from apps, `None` to pass it on.
fn handle(vk: u16, down: bool, up: bool) -> Option<LRESULT> {
    if trigger::capturing() {
        return capture(vk, down, up);
    }
    CAP_ACTIVE.store(false, Ordering::Relaxed);
    if up && vk != 0 && CAP_SWALLOW_UP.compare_exchange(vk, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        return Some(SWALLOW);
    }

    let spec = SPEC.load(Ordering::Relaxed);
    let solo = spec & SOLO_FLAG != 0;

    if modifier(vk).is_some() {
        if solo && vk == spec as u16 {
            if down && !TRIGGER.swap(true, Ordering::Relaxed) {
                ABORTED.store(false, Ordering::Relaxed);
                send(Input::Press);
            } else if up && TRIGGER.swap(false, Ordering::Relaxed) && !ABORTED.swap(false, Ordering::Relaxed) {
                send(Input::Release);
            }
        }
        // Other modifiers don't abort a solo trigger: AltGr repeats a
        // synthetic Left Ctrl alongside Right Alt.
        return None;
    }

    if vk == VK_ESCAPE {
        if down {
            if ESC_SWALLOWED.load(Ordering::Relaxed) {
                return Some(SWALLOW);
            }
            if ESCAPE_WANTED.load(Ordering::Relaxed) {
                ESC_SWALLOWED.store(true, Ordering::Relaxed);
                send(Input::Escape);
                return Some(SWALLOW);
            }
        } else if up && ESC_SWALLOWED.swap(false, Ordering::Relaxed) {
            return Some(SWALLOW);
        }
        return None;
    }

    if solo {
        // A chord such as Right Ctrl+C: the modifier is just a modifier.
        if down && TRIGGER.load(Ordering::Relaxed) && !ABORTED.swap(true, Ordering::Relaxed) {
            send(Input::Abort);
        }
        return None;
    }

    if vk != spec as u16 {
        return None;
    }
    let want = (spec >> 16) as u8;
    if down {
        if TRIGGER.load(Ordering::Relaxed) {
            return Some(SWALLOW); // key repeat
        }
        if logical(resync_mods()) == want {
            TRIGGER.store(true, Ordering::Relaxed);
            if want & (ALT | META) != 0 {
                crate::input::mask_menu();
            }
            send(Input::Press);
            return Some(SWALLOW);
        }
    } else if up && TRIGGER.swap(false, Ordering::Relaxed) {
        send(Input::Release);
        return Some(SWALLOW);
    }
    None
}

/// Recording a new shortcut: modifiers pass, everything else is swallowed.
fn capture(vk: u16, down: bool, up: bool) -> Option<LRESULT> {
    // AltGr sends a synthetic Left Ctrl with Right Alt.
    const ALTGR: u8 = 0x01 | 0x20;
    if !CAP_ACTIVE.swap(true, Ordering::Relaxed) {
        CAP_SEEN.store(0, Ordering::Relaxed);
        CAP_KEY.store(false, Ordering::Relaxed);
        CAP_SWALLOW_UP.store(0, Ordering::Relaxed);
        // A trigger held right now must not fire when it is released.
        if TRIGGER.swap(false, Ordering::Relaxed) {
            send(Input::Abort);
        }
    }
    if let Some((_, bit, _, solo)) = modifier(vk) {
        let mods = MODS.load(Ordering::Relaxed);
        if down {
            CAP_SEEN.fetch_or(bit, Ordering::Relaxed);
        }
        trigger::capture_held(logical(mods));
        if up && mods == 0 {
            let seen = CAP_SEEN.load(Ordering::Relaxed);
            if !CAP_KEY.load(Ordering::Relaxed) && (seen == bit || (seen == ALTGR && bit & ALTGR != 0)) {
                trigger::capture_solo(if seen == ALTGR { Some(Solo::RightAlt) } else { solo });
            }
            CAP_SEEN.store(0, Ordering::Relaxed);
            CAP_KEY.store(false, Ordering::Relaxed);
        }
        return None;
    }
    if down {
        CAP_KEY.store(true, Ordering::Relaxed);
        let mods = logical(resync_mods());
        if trigger::capture_key(mods, vk, vk == VK_ESCAPE) {
            CAP_ACTIVE.store(false, Ordering::Relaxed);
            CAP_SWALLOW_UP.store(vk, Ordering::Relaxed);
            if mods & (ALT | META) != 0 {
                crate::input::mask_menu();
            }
        }
    }
    Some(SWALLOW)
}

/// Installs the hook on a dedicated thread that does nothing but pump
/// messages, so a busy UI thread can never delay key handling.
pub fn start(tx: Sender<KeyEvent>) {
    let _ = TX.set(tx);
    if std::env::var_os("CHATTY_ACCEPT_INJECTED").is_some() {
        log::warn!("accepting injected trigger keys (test mode)");
        ACCEPT_INJECTED.store(true, Ordering::Relaxed);
    }
    std::thread::Builder::new()
        .name("hook".into())
        .spawn(|| unsafe {
            let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) {
                Ok(h) => h,
                Err(e) => {
                    log::error!("keyboard hook failed: {e}");
                    return;
                }
            };
            log::info!("keyboard hook installed ({:?})", hook.0);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = DispatchMessageW(&msg);
            }
        })
        .expect("spawn hook thread");
}
