# chatty design note

One Rust process, tray only (menu bar on macOS; see "macOS" at the end). Hold the shortcut (Ctrl+Space by
default, any chord or a right-side modifier alone; `trigger.rs`) to dictate;
release to paste; tap to press Enter. Toggle mode: press to start, press
again to paste.

## Crates

| Need | Choice | Why |
|---|---|---|
| Speech | `transcribe-cpp` 0.5.1 linked to the **prebuilt** `transcribe-native-*-windows-x86_64-cpu-vulkan` bundle | no C++ build; Vulkan + CPU backends load at runtime |
| Win32 (hook, tray, overlay, clipboard, SendInput) | `windows` | direct API, nothing else |
| Microphone | `cpal` (WASAPI) | small, pure Rust |
| Ring buffer | `rtrb` | lock-free SPSC between the audio callback and the engine |
| Stats window | raw Win32 + GDI (double-buffered, scrollable) | egui/eframe was ~70% of the clean build time and 6 MB of the exe |
| SQLite | own 200-line FFI to Windows' `winsqlite3.dll` via `raw-dylib` | nothing compiled, nothing shipped |
| Config | `toml` + `toml_edit` | tray edits keep comments |
| Downloads | `ureq` with native-tls (SChannel) | no `ring`/C build |
| Cleanup LLM | llama.cpp **prebuilt** Vulkan DLLs, loaded at runtime | no C++ build |

Nothing in the dependency graph compiles C or C++.

### Prebuilt native libraries

`scripts/fetch-native.ps1` reads the transcribe.cpp version from the
`transcribe-cpp` line in `Cargo.toml` (the only pin), downloads the release
tarball (SHA-256 pinned) and assembles the install prefix that
`transcribe-cpp-sys`'s `TRANSCRIBE_DIR` path expects. The Windows bundle
ships only DLLs, so the script generates `lib/transcribe.lib` from
`transcribe.dll`'s exports (`dumpbin` + `lib`) and writes
`lib/transcribe-link.json` (shared, backend_dl). `.cargo/config.toml` sets
`TRANSCRIBE_DIR`. The sys crate copies `bin/*.dll` next to the exe.

llama.cpp's release ships its own `ggml.dll`/`ggml-base.dll`, a different
build with the same file names as transcribe.cpp's, already loaded in the
process. `llama.dll` is therefore loaded inside a side-by-side activation
context (`llama\llama.manifest`), which redirects its imports to its own
copies; the code checks the resolved path of `ggml.dll`.

## Threads and channels

```
hook thread ─ WH_KEYBOARD_LL callback: classify, flip atomics, send, return
     │ KeyEvent{Press|Release|Escape, at}
     ▼
coordinator ─ pure state machine (coordinator.rs) + effect executor
     │ Begin / Finish / Cancel                ▲ ProcessingFinished / StartFailed
     ▼                                        │
engine ──── model, VAD, cleanup LLM; drains ring every 20 ms, streams or
     │       previews, text pipeline, paste, then reports finished
     ├─ audio control thread: owns the WASAPI stream (open lazily, pause
     │    between dictations, close after mic_keep_open_secs)
     │    WASAPI callback ──rtrb──▶ engine
     ├─ download threads (on demand)
     └─ stats writer thread ── SQLite
main thread ─ message loop: tray icon + flyout, overlay window, clipboard owner
   also the statistics window (created on first open, hidden on close);
   its report is computed on a short-lived thread
config watcher ─ FindFirstChangeNotification, reloads config.toml
```

The hook callback never blocks: it reads/writes atomics and does one
`mpsc::Sender::send`. Our own injected keys carry `LLKHF_INJECTED` and pass
through.

## State machine

`Idle → Armed(pressed_at)` on key-down. The coordinator waits with
`recv_timeout` until `pressed_at + threshold`:

* deadline reached while held → `Recording` (`Start`): the microphone opens
  only now, so a tap never opens it;
* key-up before the deadline → `Submit` (Enter);
* key-up while recording → `Processing` (`Stop`);
* Escape while armed/recording → cancel (Escape is swallowed only then).
* `Abort` (a modifier-only trigger became part of a chord) → like Escape.

Toggle mode (`trigger_mode = "toggle"`) has no deadline: key-down arms,
key-up starts recording with the audio since key-down, the next
press-and-release stops. Acting on key-ups lets `Abort` undo a press before
anything happens; it never cancels a running recording. A press while
`Processing` starts the next recording when the pipeline drains.

While `Processing`, one press is remembered with its real key-down time
(from Handy 6b217ab6): a tap becomes an Enter after the pipeline drains; a
hold becomes `Armed` with the original key-down and starts recording at once
if the threshold already passed. The engine reports `ProcessingFinished`
only after Ctrl+V was sent **and** the clipboard restored, unlike Handy's
`FinishGuard`, so Enter always lands after the text.

No release grace window: Windows repeats key-downs only, so a grace window
would only add latency. Key repeats are dropped in the hook; a 30 ms press
debounce covers switch bounce. Before Ctrl+V or Enter the executor waits
until the trigger's modifiers and key are physically up. Chords with Alt or
Win send an unassigned key (0xE8) when swallowed, so releasing the modifier
doesn't open the menu bar or the Start menu.

The settings page records a new shortcut through the same hook: while
`trigger::CAPTURING` is set, non-modifier keys are swallowed and the first
chord (or a right-side modifier pressed and released alone) is written to
`trigger`. Escape cancels; it gives up after 15 s or when the page changes.

## Pipeline

1. Transcribe: streaming models (`parakeet-unified`, `nemotron`, `voxtral`)
   stream for real: 20 ms feeds, `finalize` on release. Offline models
   re-transcribe the growing buffer every `preview_interval_ms`; the
   coordinator cancels that run's `CancelToken` the moment the key comes up,
   then the final run covers only the VAD-trimmed speech.
2. Silero VAD v6.2 is streamed alongside (512-sample frames): speech time,
   silence ratio, trim range, and "empty" detection.
3. Fillers: `any` list always; per-language lists only when the output
   language is known (German "um" is a word).
4. Custom words: per-word minimum similarity; default by length (≤4 chars
   exact only). Phonetic bonus is +0.05 and only for ≥6 chars. Multi-word
   candidates must start with the word's first letter. Every correction is
   logged with its score.
5. Optional LLM cleanup (S1-mini by Superwhisper by default). Output is
   rejected on prompt leakage, length ratio outside [0.5, 1.4], or
   normalized edit distance > 0.45; raw and cleaned text are both stored.
6. Paste: save clipboard → set text (excluded from clipboard history) →
   60 ms → Ctrl+V → 60 ms → restore if unchanged. Elevated foreground
   windows (UIPI) get the text left on the clipboard and a notice.

## Files

```
src/main.rs         startup, coordinator thread, autostart
src/hook.rs         WH_KEYBOARD_LL
src/coordinator.rs  state machine + tests
src/engine.rs       recording, streaming/preview, VAD, pipeline, paste
src/audio.rs        WASAPI capture, ring buffer, resampler
src/text.rs         fillers, custom words + tests
src/cleanup.rs      LLM prompt + drift guard + tests
src/llama.rs        llama.dll binding (activation context)
src/models.rs       curated model list, verified downloads
src/stats.rs        schema, writer, report queries
src/stats_ui.rs     statistics window (GDI)
src/sqlite.rs       winsqlite3 FFI
src/overlay.rs      click-through overlay
src/tray.rs         tray icon
src/ui/flyout.rs    tray flyout: last transcript, quick settings
src/update.rs       update check and self-update from GitHub releases
src/clipboard.rs, input.rs, config.rs, paths.rs, logger.rs, wav.rs, bench.rs
```

## Releases and updates

To release: bump `version` in Cargo.toml, commit, tag `vX.Y.Z` and push
the tag. CI checks that the tag matches Cargo.toml, then publishes a
GitHub release with `chatty-X.Y.Z-windows-x64.zip` and its `.sha256`. A tag
with a suffix (`v0.3.0-beta.1`) becomes a pre-release, which only the beta
channel sees.

The app (`update_channel`: stable, beta or off) asks the GitHub API at
startup and every six hours. A newer release puts an "Update to X.Y.Z"
button in the sidebar. Installing downloads the zip to
`%LOCALAPPDATA%\chatty\update`, checks the SHA-256, unpacks it with
Windows' `tar.exe` and copies it over the install folder. Files in use
(chatty.exe, the DLLs) are renamed to `*.old` first, which Windows allows
while they run; a failed copy puts everything back. The new exe starts
with `CHATTY_UPDATED_FROM` set, waits up to 30 s for the old process to
release the single-instance mutex, and deletes the `*.old` files. Config
and data live outside the install folder and are untouched.

On macOS the updater looks for `chatty-X.Y.Z-macos-arm64.zip` (published
on the same releases as the Windows zip), unpacks it
with `ditto` into `~/Library/Application Support/chatty/update` and
replaces the whole bundle: the running `chatty.app` is renamed to
`chatty.app.old` and the new one moved into its place (put back on
failure). The new executable is started directly (not through `open`) so
it sees `CHATTY_UPDATED_FROM` and waits for the old process's lock file;
it then deletes `chatty.app.old`. Builds not running from a `chatty.app`
don't update. The bundle is ad-hoc signed, so macOS may ask for
Accessibility again after an update.

Debug builds and builds run from a `target` folder never update.
`CHATTY_UPDATE_FEED=<url>` replaces the releases API URL for testing.

## Simplifications (noted, deliberate)

* Paste is plain save/set/Ctrl+V/restore with fixed delays, not Handy's
  delayed-render read receipts.
* Local day/hour/weekday are computed in Rust at insert time (DST-correct)
  because `winsqlite3` returns NULL for SQLite's `'localtime'` modifier.
* Clipboard formats backed by GDI handles (bitmaps, metafiles) are not
  saved; Windows re-synthesizes CF_BITMAP from a saved CF_DIB.
* The stats window is plain GDI: text, filled rectangles and a few buttons
  laid out into a flat item list. `chatty --stats` opens it standalone.
* Release uses thin LTO (16 codegen units): fat LTO with one codegen unit
  made the final crate a 57 s serial step and the clean CI build too slow.
* transcribe.cpp 0.5.1 rejects the literal language "auto" for nemotron;
  chatty passes no language, which selects the model's auto slot.

## Testing without hardware

* `CHATTY_TEST_WAV=<wav>` replays a file as the microphone (real-time pace,
  from the start of each recording).
* `CHATTY_ACCEPT_INJECTED=1` lets synthesized trigger keys through the hook
  (chatty's own Ctrl+V/Enter are tagged and still ignored).
* `scripts/e2e.ps1 -HoldMs N [-Escape]` sends Ctrl+Space like a keyboard,
  including key repeats.
* `chatty --bench <wav> [models]` and `--bench-cleanup <text> [model]`
  print per-stage timings.

## macOS

The engine, coordinator, text pipeline, cleanup, models, statistics, the
immediate-mode window (pages, widgets) and the overlay's layout and drawing
are shared. Each platform supplies the same small interfaces; the macOS
files are picked with `#[cfg_attr(target_os = "macos", path = ...)]`:

| Windows | macOS | What |
|---|---|---|
| `hook.rs` (WH_KEYBOARD_LL) | `mac/hook.rs` (Quartz event tap) | trigger, Escape |
| `input.rs` (SendInput, UI Automation) | `mac/input.rs` (CGEventPost, AXUIElement) | ⌘V / Return, focused-field check |
| `clipboard.rs` (delayed rendering) | `mac/clipboard.rs` (NSPasteboardItem data provider) | save, lazy set, read confirmation, restore |
| `tray.rs` (Shell_NotifyIcon) | `mac/tray.rs` (NSStatusItem) | icon, menu |
| `ui/gfx.rs` (Direct2D, DirectWrite) | `ui/gfx_mac.rs` (CoreGraphics, CoreText, SF Symbols) | drawing |
| `ui/host_win.rs` (HWND) | `ui/host_mac.rs` (NSWindow + NSView) | window, input |
| `overlay/win.rs` (layered window) | `overlay/mac.rs` (non-activating NSPanel) | overlay window |
| `logi/win.rs` (HID file handles) | `logi/mac.rs` (IOHIDDevice) | HID++ transport |
| `win.rs` (mutex, Run key, message loop) | `mac/mod.rs` (flock, LaunchAgent, NSApplication) | process |

* AppKit is driven through `objc2`'s untyped `msg_send!` and a few small
  runtime-built classes (the window and overlay views, a window delegate, a
  menu target, a pasteboard provider); the C APIs are declared in `mac/sys.rs`. No Swift, no nib.
* Every AppKit call runs on the main thread. Other threads post with
  `mac::on_main` (libdispatch) or wait with `mac::main_sync`; the
  pasteboard writes go through the main thread so AppKit calls the data
  provider there while the engine thread waits for the read.
* Both renderers draw the same DIP coordinates; on macOS into an offscreen
  BGRA bitmap that becomes the view's layer contents (and `--render` writes
  it as PNG). The Segoe Fluent Icons code points map to SF Symbols, tinted.
  DirectWrite's uniform line spacing is reproduced by laying out lines with
  `CTTypesetter` and placing baselines at 76 % of the line height.
* The event tap swallows the trigger chord and (while recording) Escape.
  Modifier-only triggers are observed, never swallowed. Keys chatty posts
  carry a tag in `kCGEventSourceUserData`. A tap the system disabled after a
  timeout is re-enabled from the callback.
* Paste confirmation works as on Windows: the text is promised, not written;
  the provider is asked only when an app reads it (no reader pid on macOS).
  The item carries `org.nspasteboard.TransientType`, so clipboard managers
  skip it.
* Native libraries: transcribe.cpp's macOS Metal bundle links as
  `libtranscribe.dylib` (found through rpaths `build.rs` adds: next to the
  binary, the bundle's `Frameworks`, and `native/transcribe/lib` for dev
  builds). llama.cpp's dylibs use versioned ggml names and their own
  `@loader_path` rpath, so `dlopen` keeps them apart from transcribe.cpp's
  ggml with no activation-context equivalent. The two Metal backends each
  define a `GGMLMetalClass`; the runtime's duplicate-class warning is
  harmless (both embed their shader library).
* SQLite is the system `libsqlite3`; local time comes from `localtime_r`;
  the config watcher is kqueue on the file and its folder (saves by rename).
* Not ported: `foreground_blocks_input` (macOS has no integrity levels that
  drop keys; secure input blocks the tap, not posting) and the process id of
  the clipboard reader.
