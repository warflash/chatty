//! Quartz event tap on its own thread, the macOS counterpart of the
//! `WH_KEYBOARD_LL` hook. The callback only classifies the key, flips an
//! atomic, enqueues an event and returns. Events chatty posts itself carry
//! a tag in `kCGEventSourceUserData` and pass untouched. (Keys other
//! processes synthesize count as real, so `CHATTY_ACCEPT_INJECTED` is not
//! needed here.)
//!
//! The trigger (`trigger::Trigger`, `trigger` in config.toml) is a chord,
//! whose main key is swallowed so apps never see it, or a right-side
//! modifier (or fn) held alone. Modifier changes are never swallowed;
//! pressing any other key while a modifier trigger is held makes it a
//! normal modifier again (`Input::Abort`, so a chord like Option+L never
//! presses Return or records). While recording, Escape is swallowed too.
//!
//! While the settings page records a new shortcut, every non-modifier key
//! is swallowed and the first acceptable chord (or a right-side modifier
//! pressed and released alone) becomes the trigger.
//!
//! Needs Accessibility access; until it is granted the tap cannot be created
//! and the thread retries every two seconds.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

use crate::coordinator::Input;
use crate::mac::sys::*;
use crate::trigger::{self, ALT, CTRL, META, SHIFT, Solo, Trigger};

#[derive(Debug, Clone, Copy)]
pub struct KeyEvent {
    pub input: Input,
    pub at: Instant,
}

/// Tag in `kCGEventSourceUserData` on keys chatty posts.
pub const OUR_INPUT: i64 = 0x6368_6174; // "chat"

const KEY_ESCAPE: i64 = 0x35;

/// Modifier keys: (keycode, flag bit while down, logical modifier, solo trigger).
const MODIFIERS: [(i64, u64, u8, Option<Solo>); 9] = [
    (0x3B, NX_DEVICELCTLKEYMASK, CTRL, None),
    (0x3E, NX_DEVICERCTLKEYMASK, CTRL, Some(Solo::RightCtrl)),
    (0x38, NX_DEVICELSHIFTKEYMASK, SHIFT, None),
    (0x3C, NX_DEVICERSHIFTKEYMASK, SHIFT, Some(Solo::RightShift)),
    (0x3A, NX_DEVICELALTKEYMASK, ALT, None),
    (0x3D, NX_DEVICERALTKEYMASK, ALT, Some(Solo::RightAlt)),
    (0x37, NX_DEVICELCMDKEYMASK, META, None),
    (0x36, NX_DEVICERCMDKEYMASK, META, Some(Solo::RightMeta)),
    (0x3F, kCGEventFlagMaskSecondaryFn, 0, Some(Solo::Fn)),
];

fn modifier_index(key: i64) -> Option<usize> {
    MODIFIERS.iter().position(|m| m.0 == key)
}

/// The four chord modifiers in an event's flags.
fn logical(flags: u64) -> u8 {
    let mut m = 0;
    for (mask, bit) in [
        (kCGEventFlagMaskControl, CTRL),
        (kCGEventFlagMaskShift, SHIFT),
        (kCGEventFlagMaskAlternate, ALT),
        (kCGEventFlagMaskCommand, META),
    ] {
        if flags & mask != 0 {
            m |= bit;
        }
    }
    m
}

/// The trigger, packed: bit 31 = solo (low bits: index into `MODIFIERS`),
/// else bits 16..24 = modifiers, low 16 bits = the key's keycode.
static SPEC: AtomicU32 = AtomicU32::new(0);
const SOLO_FLAG: u32 = 1 << 31;

static TRIGGER: AtomicBool = AtomicBool::new(false);
/// A modifier trigger turned into a plain modifier by another key.
static ABORTED: AtomicBool = AtomicBool::new(false);
static ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);
/// Set by the coordinator while armed or recording.
pub static ESCAPE_WANTED: AtomicBool = AtomicBool::new(false);
static TX: OnceLock<Sender<KeyEvent>> = OnceLock::new();

// Shortcut recorder state (tap thread only).
static CAP_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Modifiers (bits by `MODIFIERS` index) pressed since all were last up.
static CAP_SEEN: AtomicU16 = AtomicU16::new(0);
/// A non-modifier key was pressed since all modifiers were last up.
static CAP_KEY: AtomicBool = AtomicBool::new(false);
/// The recorded key, whose key-up is swallowed after recording ends.
static CAP_SWALLOW_UP: AtomicI64 = AtomicI64::new(-1);

struct Tap(CFMachPortRef);
// SAFETY: the mach port is only re-enabled, which CoreGraphics allows from the callback thread.
unsafe impl Send for Tap {}
unsafe impl Sync for Tap {}
static TAP: OnceLock<Tap> = OnceLock::new();

/// Applies the `trigger` config value.
pub fn set_trigger(spec: &str) {
    let t = Trigger::from_config(spec);
    let packed = match t {
        Trigger::Solo(s) => SOLO_FLAG | MODIFIERS.iter().position(|m| m.3 == Some(s)).unwrap_or(0) as u32,
        Trigger::Chord { mods, key } => ((mods as u32) << 16) | key.mac as u32,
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
    let flags = unsafe { CGEventSourceFlagsState(kCGEventSourceStateHIDSystemState) };
    let spec = SPEC.load(Ordering::Relaxed);
    if spec & SOLO_FLAG != 0 {
        let (_, bit, _, _) = MODIFIERS[(spec & 0xFF) as usize % MODIFIERS.len()];
        return flags & bit != 0;
    }
    // The physical key state, not just our flag: a missed key-up must not
    // block pasting forever.
    let mods = (spec >> 16) as u8;
    logical(flags) & mods != 0
        || unsafe { CGEventSourceKeyState(kCGEventSourceStateHIDSystemState, spec as u16) }
}

fn send(input: Input) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(KeyEvent { input, at: Instant::now() });
    }
}

unsafe extern "C" fn callback(_proxy: *mut c_void, ty: u32, event: CGEventRef, _user: *mut c_void) -> CGEventRef {
    if ty == kCGEventTapDisabledByTimeout || ty == kCGEventTapDisabledByUserInput {
        // The system disables a tap that once took too long; turn it back on.
        if let Some(t) = TAP.get() {
            unsafe { CGEventTapEnable(t.0, true) };
        }
        log::warn!("event tap re-enabled after {}", if ty == kCGEventTapDisabledByTimeout { "a timeout" } else { "user input" });
        return event;
    }
    if unsafe { CGEventGetIntegerValueField(event, kCGEventSourceUserData) } == OUR_INPUT {
        return event;
    }
    let key = unsafe { CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) };
    let flags = unsafe { CGEventGetFlags(event) };
    let swallow = std::ptr::null_mut();
    let capturing = trigger::capturing();
    if !capturing {
        CAP_ACTIVE.store(false, Ordering::Relaxed);
    }

    if ty == kCGEventFlagsChanged {
        if capturing {
            capture_flags(key, flags);
            return event;
        }
        let spec = SPEC.load(Ordering::Relaxed);
        if spec & SOLO_FLAG != 0 {
            let (code, bit, _, _) = MODIFIERS[(spec & 0xFF) as usize % MODIFIERS.len()];
            if key == code {
                let down = flags & bit != 0;
                if down && !TRIGGER.swap(true, Ordering::Relaxed) {
                    ABORTED.store(false, Ordering::Relaxed);
                    send(Input::Press);
                } else if !down && TRIGGER.swap(false, Ordering::Relaxed) && !ABORTED.swap(false, Ordering::Relaxed) {
                    send(Input::Release);
                }
            }
        }
        return event;
    }

    let down = ty == kCGEventKeyDown;
    let up = ty == kCGEventKeyUp;
    let repeat = unsafe { CGEventGetIntegerValueField(event, kCGKeyboardEventAutorepeat) } != 0;

    if capturing {
        if down && !repeat {
            capture_key(key, flags);
        }
        return swallow;
    }
    if up && CAP_SWALLOW_UP.compare_exchange(key, -1, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        return swallow;
    }

    if key == KEY_ESCAPE {
        if down {
            if ESC_SWALLOWED.load(Ordering::Relaxed) {
                return swallow;
            }
            if ESCAPE_WANTED.load(Ordering::Relaxed) {
                ESC_SWALLOWED.store(true, Ordering::Relaxed);
                send(Input::Escape);
                return swallow;
            }
        } else if up && ESC_SWALLOWED.swap(false, Ordering::Relaxed) {
            return swallow;
        }
        return event;
    }

    let spec = SPEC.load(Ordering::Relaxed);
    if spec & SOLO_FLAG != 0 {
        // A chord (Option+L, ⌘C): the modifier is just a modifier.
        if down && TRIGGER.load(Ordering::Relaxed) && !ABORTED.swap(true, Ordering::Relaxed) {
            send(Input::Abort);
        }
        return event;
    }

    if key != (spec & 0xFFFF) as i64 {
        return event;
    }
    if down {
        if TRIGGER.load(Ordering::Relaxed) || repeat {
            return swallow; // key repeat
        }
        if logical(flags) == (spec >> 16) as u8 {
            TRIGGER.store(true, Ordering::Relaxed);
            send(Input::Press);
            return swallow;
        }
    } else if up && TRIGGER.swap(false, Ordering::Relaxed) {
        send(Input::Release);
        return swallow;
    }
    event
}

fn capture_begin_if_needed() {
    if !CAP_ACTIVE.swap(true, Ordering::Relaxed) {
        CAP_SEEN.store(0, Ordering::Relaxed);
        CAP_KEY.store(false, Ordering::Relaxed);
        CAP_SWALLOW_UP.store(-1, Ordering::Relaxed);
        // A trigger held right now must not fire when it is released.
        if TRIGGER.swap(false, Ordering::Relaxed) {
            send(Input::Abort);
        }
    }
}

/// Recording a shortcut: a modifier changed.
fn capture_flags(key: i64, flags: u64) {
    capture_begin_if_needed();
    let Some(i) = modifier_index(key) else { return };
    let (_, bit, _, solo) = MODIFIERS[i];
    if flags & bit != 0 {
        CAP_SEEN.fetch_or(1 << i, Ordering::Relaxed);
    }
    trigger::capture_held(logical(flags));
    let any_down = MODIFIERS.iter().any(|m| flags & m.1 != 0);
    if !any_down {
        if !CAP_KEY.load(Ordering::Relaxed) && CAP_SEEN.load(Ordering::Relaxed) == 1 << i {
            trigger::capture_solo(solo);
        }
        CAP_SEEN.store(0, Ordering::Relaxed);
        CAP_KEY.store(false, Ordering::Relaxed);
    }
}

/// Recording a shortcut: a key went down (swallowed by the caller).
fn capture_key(key: i64, flags: u64) {
    capture_begin_if_needed();
    CAP_KEY.store(true, Ordering::Relaxed);
    if trigger::capture_key(logical(flags), key as u16, key == KEY_ESCAPE) {
        CAP_ACTIVE.store(false, Ordering::Relaxed);
        CAP_SWALLOW_UP.store(key, Ordering::Relaxed);
    }
}

/// Installs the tap on a dedicated thread that only runs its run loop, so a
/// busy main thread can never delay key handling.
pub fn start(tx: Sender<KeyEvent>) {
    let _ = TX.set(tx);
    std::thread::Builder::new()
        .name("hook".into())
        .spawn(|| unsafe {
            let mask = (1u64 << kCGEventKeyDown) | (1u64 << kCGEventKeyUp) | (1u64 << kCGEventFlagsChanged);
            let mut asked = false;
            let mut noticed = false;
            let port = loop {
                if crate::mac::accessibility_trusted(!asked) {
                    let port = CGEventTapCreate(
                        kCGSessionEventTap,
                        kCGHeadInsertEventTap,
                        kCGEventTapOptionDefault,
                        mask,
                        callback,
                        std::ptr::null_mut(),
                    );
                    if !port.is_null() {
                        break port;
                    }
                }
                asked = true;
                if !noticed {
                    noticed = true;
                    log::warn!("keyboard tap unavailable: Accessibility access not granted yet");
                    crate::overlay::notice("Allow chatty in System Settings › Privacy & Security › Accessibility");
                }
                sleep_ms(2000);
            };
            let _ = TAP.set(Tap(port));
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0);
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(port, true);
            log::info!("keyboard tap installed");
            if noticed {
                crate::overlay::notice("chatty is ready: press the shortcut to dictate");
            }
            CFRunLoopRun();
        })
        .expect("spawn hook thread");
}
