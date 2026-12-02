//! `config.toml`: next to the exe if present there, else `%APPDATA%\chatty`
//! (macOS: `~/Library/Application Support/chatty`).
//! Reloaded on change. The settings page and the tray menu edit keys in
//! place with `toml_edit`, so comments survive.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CustomWord {
    pub word: String,
    /// Minimum similarity in [0.5, 1]; `None` uses the length-based default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strictness: Option<f32>,
}

impl<'de> Deserialize<'de> for CustomWord {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Plain(String),
            Full { word: String, strictness: Option<f32> },
        }
        Ok(match Repr::deserialize(d)? {
            Repr::Plain(word) => CustomWord { word, strictness: None },
            Repr::Full { word, strictness } => CustomWord { word, strictness },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FillerWords {
    /// Removed in every language.
    #[serde(default)]
    pub any: Vec<String>,
    /// Removed only when the output language is known: `en = [...]`.
    #[serde(flatten)]
    pub by_lang: HashMap<String, Vec<String>>,
}

impl Default for FillerWords {
    fn default() -> Self {
        let mut by_lang = HashMap::new();
        by_lang.insert("en".into(), vec!["um".into(), "umm".into(), "ah".into(), "er".into(), "erm".into()]);
        by_lang.insert("de".into(), vec!["äh".into(), "ähm".into(), "öhm".into(), "hm".into()]);
        FillerWords {
            any: ["uh", "uhm", "uhh", "hmm", "mmm", "ehm"].map(String::from).to_vec(),
            by_lang,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cleanup {
    pub enabled: bool,
    /// Cleanup model id from `models::CLEANUP`.
    pub model: String,
    /// S1-mini control line values.
    pub styling: String,
    pub structure: String,
    pub context: String,
    /// Fall back to the raw text when cleaned/raw length leaves this range.
    pub min_length_ratio: f32,
    pub max_length_ratio: f32,
    /// Fall back when edit distance / raw length exceeds this.
    pub max_edit_ratio: f32,
    /// Layers offloaded to the GPU (99 = all).
    pub gpu_layers: i32,
}

impl Default for Cleanup {
    fn default() -> Self {
        Cleanup {
            enabled: false,
            model: "s1-mini".into(),
            styling: "semi-formal".into(),
            structure: "prose".into(),
            context: "general".into(),
            min_length_ratio: 0.5,
            max_length_ratio: 1.4,
            max_edit_ratio: 0.45,
            gpu_layers: 99,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Input device name as the OS shows it; empty = system default.
    pub microphone: String,
    /// The dictation shortcut (`trigger::Trigger::parse`): a chord such as
    /// "ctrl+space" or "ctrl+numpad_divide", or a right-side modifier alone
    /// ("right_ctrl", "right_alt"; macOS also "fn").
    pub trigger: String,
    /// "hold": record while the trigger is held, a short tap presses Enter.
    /// "toggle": press once to start, again to stop and paste.
    pub trigger_mode: String,
    pub hold_threshold_ms: u64,
    /// Speech model id from `models::ASR`.
    pub model: String,
    /// "auto", "en", "de", ...
    pub language: String,
    /// "auto", "vulkan" (Windows), "metal" (macOS) or "cpu".
    pub backend: String,
    /// Unload the speech model after this many idle minutes (0 = never).
    pub idle_unload_minutes: u64,
    /// Keep the microphone stream open this long after a dictation (0 = close
    /// immediately). Reopening costs tens of milliseconds.
    pub mic_keep_open_secs: u64,
    pub paste_delay_before_ms: u64,
    pub paste_delay_after_ms: u64,
    /// Live preview cadence for offline (non-streaming) models.
    pub preview_interval_ms: u64,
    /// "segments": full-context passes (live-corrected preview, final pass
    /// on release). "stream": the model's streaming decoder (lower load,
    /// for CPU-only use).
    pub decode: String,
    /// Silero VAD speech probability threshold.
    pub vad_threshold: f32,
    pub remove_fillers: bool,
    pub filler_words: FillerWords,
    pub custom_words: Vec<CustomWord>,
    pub cleanup: Cleanup,
    /// Dictations whose audio is kept for the history view.
    pub history_size: usize,
    /// Your typing speed, for "time saved".
    pub typing_wpm: f32,
    pub autostart: bool,
    /// Before pasting, ask UI Automation whether a text field has focus; if
    /// clearly not, show the transcript with a Copy button instead.
    pub check_focus: bool,
    /// Use the top button of a Logitech mouse (MX Vertical) as the trigger,
    /// diverted over HID++ while chatty runs.
    pub mouse_button: bool,
    /// Press Enter after a confirmed paste (send the message right away).
    pub auto_enter: bool,
    /// Without auto_enter: put a space after the pasted text so the next
    /// dictation doesn't run into it.
    pub trailing_space: bool,
    /// Text font for the overlay and window: empty for Segoe UI Variable,
    /// an installed family name, or a path to a .ttf / .otf file.
    pub font: String,
    pub overlay: bool,
    /// Updates from GitHub releases: "stable", "beta" (pre-releases too) or "off".
    pub update_channel: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            microphone: String::new(),
            trigger: crate::trigger::DEFAULT.into(),
            trigger_mode: "hold".into(),
            hold_threshold_ms: 300,
            model: "parakeet-unified-en-0.6b".into(),
            language: "auto".into(),
            backend: "auto".into(),
            idle_unload_minutes: 60,
            mic_keep_open_secs: 120,
            paste_delay_before_ms: 60,
            paste_delay_after_ms: 60,
            preview_interval_ms: 300,
            decode: "segments".into(),
            vad_threshold: 0.5,
            remove_fillers: true,
            filler_words: FillerWords::default(),
            custom_words: Vec::new(),
            cleanup: Cleanup::default(),
            history_size: 20,
            typing_wpm: 45.0,
            autostart: true,
            check_focus: true,
            mouse_button: true,
            auto_enter: false,
            trailing_space: true,
            font: String::new(),
            overlay: true,
            update_channel: "stable".into(),
        }
    }
}

/// Values taken from Handy's settings on first run.
#[derive(Debug, Default)]
struct HandySeed {
    microphone: Option<String>,
    custom_words: Vec<String>,
    remove_fillers: Option<bool>,
    paste_before: Option<u64>,
    paste_after: Option<u64>,
    hold_threshold: Option<u64>,
}

fn read_handy_seed() -> HandySeed {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    let Some(base) = base else { return HandySeed::default() };
    let path = base.join("com.pais.handy").join("settings_store.json");
    let Ok(text) = std::fs::read_to_string(&path) else { return HandySeed::default() };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return HandySeed::default() };
    let s = &json["settings"];
    log::info!("seeding config from {}", path.display());
    HandySeed {
        microphone: s["selected_microphone"].as_str().map(String::from),
        custom_words: s["custom_words"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default(),
        remove_fillers: s["filler_word_removal_enabled"].as_bool(),
        paste_before: s["paste_delay_ms"].as_u64(),
        paste_after: s["paste_delay_after_ms"].as_u64(),
        hold_threshold: s["hold_threshold_ms"].as_u64(),
    }
}

fn toml_str(s: &str) -> String {
    toml_edit::Value::from(s).to_string().trim().to_string()
}

/// The commented file written on first run.
fn template(seed: &HandySeed) -> String {
    let d = Config::default();
    let mic = seed.microphone.clone().unwrap_or_default();
    let words = if seed.custom_words.is_empty() {
        "# { word = \"Nuxt\", strictness = 1.0 },".to_string()
    } else {
        seed.custom_words.iter().map(|w| format!("  {},", toml_str(w))).collect::<Vec<_>>().join("\n")
    };
    format!(
        r#"# chatty configuration. Saved changes apply immediately.

# Input device name as {os} shows it ("" = system default).
microphone = {mic}

# The dictation shortcut (record a new one in Settings): a chord such as
# "ctrl+space", "ctrl+shift+f9" or "ctrl+numpad_divide", or a right-side
# modifier alone: "right_ctrl", "right_shift", {solo}.
trigger = "{trigger}"
# "hold": record while held, a short tap presses Enter.
# "toggle": press once to start, again to stop and paste.
trigger_mode = "hold"
# Hold mode: hold the trigger this long to record; a shorter tap presses Enter.
hold_threshold_ms = {hold}

# Speech model (switch from the tray): parakeet-unified-en-0.6b,
# nemotron-3.5-asr-streaming-0.6b, voxtral-mini-4b-realtime-2602,
# parakeet-ultra, cohere-transcribe-03-2026, qwen3-asr-1.7b,
# granite-speech-5.0-470m-turboctc
model = "{model}"
# "auto", or a language code such as "en" or "de".
language = "auto"
# "auto" (GPU when available), "{gpu}" or "cpu".
backend = "auto"
# Unload the speech model after this many idle minutes (0 = never).
idle_unload_minutes = {idle}
# Keep the microphone open this long after a dictation (0 = close at once).
mic_keep_open_secs = {mic_keep}

# Clipboard paste timing.
paste_delay_before_ms = {before}
paste_delay_after_ms = {after}

# How often the live preview is re-transcribed (it corrects itself as you speak).
preview_interval_ms = {preview}
# "segments": every pass sees the whole sentence; the pasted text comes from
# a final pass over your speech. "stream": the model's streaming decoder
# ("Low-load mode" in Settings; cheaper, for CPU-only machines). Only the
# Parakeet Unified, Nemotron and Voxtral models have one; others ignore it.
decode = "segments"
# Silero VAD speech threshold (0..1).
vad_threshold = {vad}

remove_fillers = {fillers}

# Corrections applied after transcription. A plain string uses a default
# strictness by length (words of 4 letters or fewer must match exactly);
# a table sets the minimum similarity (0.5..1.0) for that word.
custom_words = [
{words}
]

# Keep audio of this many recent dictations for the history view.
history_size = {history}
# Your typing speed, used for "time saved".
typing_wpm = {wpm}
autostart = true
overlay = true
# Before pasting, check that a text field has focus; if clearly not, the
# transcript waits at the bottom of the screen with a Copy button.
check_focus = true
# Logitech mice: the top button (MX Vertical's DPI switch) works like the
# trigger while chatty runs. No Logitech software needed.
mouse_button = true
# Press Enter after pasting (sends the message right away).
auto_enter = false
# Without auto_enter: add a space after the text so the next dictation
# doesn't run into it.
trailing_space = true
# Font for the overlay and window: "" ({font}), an installed
# family like "Inter", or a path to a .ttf file.
font = ""
# Updates from GitHub releases: "stable", "beta" (pre-releases too) or "off".
update_channel = "stable"

[filler_words]
any = ["uh", "uhm", "uhh", "hmm", "mmm", "ehm"]
en = ["um", "umm", "ah", "er", "erm"]
de = ["äh", "ähm", "öhm", "hm"]

# Optional cleanup with a small local LLM (toggle from the tray).
[cleanup]
enabled = false
# s1-mini, qwen2.5-0.5b, qwen3.5-0.8b
model = "s1-mini"
# S1-mini control line: casual | semi-casual | semi-formal | formal,
# prose | lists, general | email.
styling = "semi-formal"
structure = "prose"
context = "general"
# Fall back to the raw text when the output drifts too far.
min_length_ratio = {minr}
max_length_ratio = {maxr}
max_edit_ratio = {maxe}
gpu_layers = 99
"#,
        mic = toml_str(&mic),
        os = crate::platform::OS_NAME,
        gpu = crate::platform::GPU_BACKEND,
        font = crate::platform::DEFAULT_FONT,
        trigger = d.trigger,
        solo = if cfg!(target_os = "macos") {
            "\"right_option\", \"right_command\" or \"fn\""
        } else {
            "\"right_alt\" or \"right_win\""
        },
        hold = seed.hold_threshold.unwrap_or(d.hold_threshold_ms),
        model = d.model,
        idle = d.idle_unload_minutes,
        mic_keep = d.mic_keep_open_secs,
        before = seed.paste_before.unwrap_or(d.paste_delay_before_ms),
        after = seed.paste_after.unwrap_or(d.paste_delay_after_ms),
        preview = d.preview_interval_ms,
        vad = d.vad_threshold,
        fillers = seed.remove_fillers.unwrap_or(true),
        history = d.history_size,
        wpm = d.typing_wpm,
        minr = d.cleanup.min_length_ratio,
        maxr = d.cleanup.max_length_ratio,
        maxe = d.cleanup.max_edit_ratio,
    )
}

pub fn parse(text: &str) -> Result<Config, String> {
    toml::from_str(text).map_err(|e| e.to_string())
}

/// Where the config lives: next to the exe if a file is there, else APPDATA.
pub fn path() -> PathBuf {
    let beside = crate::paths::exe_dir().join("config.toml");
    if beside.exists() { beside } else { crate::paths::roaming_dir().join("config.toml") }
}

/// Loads the config, creating it (seeded from Handy) on first run.
pub fn load_or_create(path: &Path) -> Config {
    if !path.exists() {
        let seed = read_handy_seed();
        let text = template(&seed);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(path, &text) {
            log::error!("cannot write {}: {e}", path.display());
        }
        return parse(&text).unwrap_or_default();
    }
    match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
        Ok(c) => c,
        Err(e) => {
            log::error!("config {}: {e}; using defaults", path.display());
            Config::default()
        }
    }
}

/// Sets top-level or dotted (`cleanup.enabled`) keys, keeping comments.
pub fn set_values(path: &Path, values: &[(&str, toml_edit::Value)]) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    for (key, value) in values {
        let mut parts: Vec<&str> = key.split('.').collect();
        let last = parts.pop().unwrap();
        let mut table = doc.as_table_mut();
        for p in parts {
            if !table.contains_key(p) {
                table.insert(p, toml_edit::Item::Table(toml_edit::Table::new()));
            }
            table = table[p].as_table_mut().ok_or_else(|| format!("{p} is not a table"))?;
        }
        match table.get_mut(last).and_then(|i| i.as_value_mut()) {
            Some(existing) => {
                let decor = existing.decor().clone();
                *existing = value.clone();
                *existing.decor_mut() = decor;
            }
            None => {
                table.insert(last, toml_edit::value(value.clone()));
            }
        }
    }
    std::fs::write(path, doc.to_string()).map_err(|e| e.to_string())
}

/// Shared, hot-reloaded configuration.
#[derive(Clone)]
pub struct Shared {
    inner: Arc<RwLock<Arc<Config>>>,
    pub path: Arc<PathBuf>,
}

impl Shared {
    pub fn new(path: PathBuf, config: Config) -> Self {
        Shared { inner: Arc::new(RwLock::new(Arc::new(config))), path: Arc::new(path) }
    }

    pub fn get(&self) -> Arc<Config> {
        self.inner.read().unwrap().clone()
    }

    fn replace(&self, config: Config) -> Arc<Config> {
        let new = Arc::new(config);
        *self.inner.write().unwrap() = new.clone();
        new
    }

    pub fn set(&self, values: &[(&str, toml_edit::Value)]) {
        if let Err(e) = set_values(&self.path, values) {
            log::error!("cannot update config: {e}");
        }
        // The watcher picks the change up and notifies everyone.
    }
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Re-reads the config after a change notification; calls `on_change` when
/// it parsed and differs.
fn reload(shared: &Shared, path: &Path, last: &mut Option<SystemTime>, on_change: &impl Fn(&Config, &Config)) {
    let now = mtime(path);
    if now == *last {
        return;
    }
    *last = now;
    let Ok(text) = std::fs::read_to_string(path) else { return };
    match parse(&text) {
        Ok(config) => {
            let old = shared.get();
            if *old == config {
                return;
            }
            let new = shared.replace(config);
            log::info!("config reloaded");
            on_change(&old, &new);
        }
        Err(e) => {
            log::error!("config not reloaded: {e}");
            crate::overlay::notice(&format!("config.toml: {}", e.lines().next().unwrap_or("")));
        }
    }
}

/// Watches the config's directory and calls `on_change(old, new)` after a
/// successful reload. Blocks in the kernel between changes (no polling).
#[cfg(windows)]
pub fn watch(shared: Shared, on_change: impl Fn(&Config, &Config) + Send + 'static) {
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FindFirstChangeNotificationW,
        FindNextChangeNotification,
    };
    use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows::core::HSTRING;

    std::thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            let path = shared.path.as_ref().clone();
            let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
            let handle = match unsafe {
                FindFirstChangeNotificationW(
                    &HSTRING::from(dir.as_os_str()),
                    false,
                    FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
                )
            } {
                Ok(h) => h,
                Err(e) => {
                    log::error!("config watch failed: {e}");
                    return;
                }
            };
            let mut last = mtime(&path);
            loop {
                if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0 {
                    return;
                }
                // Editors write in several steps; let them finish.
                std::thread::sleep(std::time::Duration::from_millis(150));
                let _ = unsafe { FindNextChangeNotification(handle) };
                reload(&shared, &path, &mut last, &on_change);
            }
        })
        .expect("spawn config watcher");
}

/// Watches the config file and its directory with kqueue (editors that save
/// by rename only touch the directory) and calls `on_change(old, new)` after
/// a successful reload. Blocks in the kernel between changes.
#[cfg(target_os = "macos")]
pub fn watch(shared: Shared, on_change: impl Fn(&Config, &Config) + Send + 'static) {
    std::thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            let path = shared.path.as_ref().clone();
            let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
            let open = |p: &Path| {
                let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap_or_default();
                unsafe { libc::open(c.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC) }
            };
            let kq = unsafe { libc::kqueue() };
            let dir_fd = open(&dir);
            if kq < 0 || dir_fd < 0 {
                log::error!("config watch failed: {}", std::io::Error::last_os_error());
                return;
            }
            let watch_fd = |fd: i32| {
                let ev = libc::kevent {
                    ident: fd as usize,
                    filter: libc::EVFILT_VNODE,
                    flags: libc::EV_ADD | libc::EV_CLEAR,
                    fflags: libc::NOTE_WRITE | libc::NOTE_EXTEND | libc::NOTE_RENAME | libc::NOTE_DELETE | libc::NOTE_ATTRIB,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                unsafe { libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
            };
            watch_fd(dir_fd);
            let mut file_fd = open(&path);
            if file_fd >= 0 {
                watch_fd(file_fd);
            }
            let mut last = mtime(&path);
            loop {
                let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
                let n = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut ev, 1, std::ptr::null()) };
                if n < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return;
                }
                // The directory is also the data folder (log, stats.db and its
                // journal, models), so most of its events are not about the
                // config. Skip them unless the file itself was replaced or
                // touched; an editor's save by rename changes its mtime.
                if ev.ident == dir_fd as usize && mtime(&path) == last {
                    continue;
                }
                // Editors write in several steps; let them finish.
                std::thread::sleep(std::time::Duration::from_millis(150));
                // A save by rename replaces the file: watch the new one.
                if file_fd >= 0 {
                    unsafe { libc::close(file_fd) };
                }
                file_fd = open(&path);
                if file_fd >= 0 {
                    watch_fd(file_fd);
                }
                reload(&shared, &path, &mut last, &on_change);
            }
        })
        .expect("spawn config watcher");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_parses_with_seed() {
        let seed = HandySeed {
            microphone: Some("Mikrofon (Aukey-PC-LM1E Audio)".into()),
            custom_words: vec!["Nuxt".into(), "Tailwind".into(), "Vite".into(), "NuxtLink".into(), "NuxtLinkLocale".into()],
            remove_fillers: Some(true),
            paste_before: Some(60),
            paste_after: Some(60),
            hold_threshold: Some(300),
        };
        let c = parse(&template(&seed)).unwrap();
        assert_eq!(c.microphone, "Mikrofon (Aukey-PC-LM1E Audio)");
        assert_eq!(c.custom_words.len(), 5);
        assert_eq!(c.custom_words[3], CustomWord { word: "NuxtLink".into(), strictness: None });
        assert_eq!(c.paste_delay_before_ms, 60);
        assert_eq!(c.filler_words.by_lang["de"], vec!["äh", "ähm", "öhm", "hm"]);
        assert!(!c.cleanup.enabled);
        assert_eq!(c.trigger, "ctrl+space");
        assert_eq!(c.trigger_mode, "hold");
    }

    #[test]
    fn custom_word_table_form() {
        let c = parse(r#"custom_words = ["Vite", { word = "Nuxt", strictness = 0.9 }]"#).unwrap();
        assert_eq!(c.custom_words[1].strictness, Some(0.9));
    }

    #[test]
    fn set_values_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("chatty-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.toml");
        std::fs::write(&p, "# hello\nmodel = \"a\" # trailing\n[cleanup]\nenabled = false\n").unwrap();
        set_values(&p, &[("model", "b".into()), ("cleanup.enabled", true.into())]).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("# hello"));
        assert!(t.contains("model = \"b\" # trailing"));
        assert!(parse(&t).unwrap().cleanup.enabled);
        std::fs::remove_dir_all(dir).ok();
    }
}
