#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("chatty runs on Windows and macOS");

mod audio;
mod bench;
mod cleanup;
#[cfg_attr(target_os = "macos", path = "mac/clipboard.rs")]
mod clipboard;
mod config;
mod coordinator;
mod engine;
#[cfg_attr(target_os = "macos", path = "mac/hook.rs")]
mod hook;
#[cfg_attr(target_os = "macos", path = "mac/input.rs")]
mod input;
mod llama;
mod logger;
mod logi;
#[cfg(target_os = "macos")]
mod mac;
mod models;
mod overlay;
mod paths;
mod platform;
mod sqlite;
mod stats;
mod status;
mod text;
#[cfg_attr(target_os = "macos", path = "mac/tray.rs")]
mod tray;
mod trigger;
mod ui;
mod update;
mod wav;
#[cfg(windows)]
mod win;

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use coordinator::{Effect, Input, Machine, Mode};
use hook::KeyEvent;
use tray::TrayState;

#[cfg(windows)]
use win as os;
#[cfg(target_os = "macos")]
use mac as os;

/// The coordinator thread: feeds key events to the state machine and
/// executes its effects. Never blocks on the pipeline.
fn coordinate(rx: Receiver<KeyEvent>, engine: engine::Handle, cfg: config::Shared, stats: stats::Writer) {
    let c = cfg.get();
    let mut m = Machine::new(Duration::from_millis(c.hold_threshold_ms), Mode::from_config(&c.trigger_mode));
    loop {
        let event = match m.next_deadline() {
            Some(deadline) => match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(e) => Some(e),
                Err(_) => return,
            },
        };
        let c = cfg.get();
        m.threshold = Duration::from_millis(c.hold_threshold_ms);
        m.mode = Mode::from_config(&c.trigger_mode);
        let effect = match event {
            Some(e) => {
                log::debug!("input {:?} (+{:?} queued)", e.input, e.at.elapsed());
                if matches!(e.input, Input::ProcessingFinished | Input::StartFailed) {
                    tray::set_state(TrayState::Idle);
                }
                m.on_input(e.input, e.at)
            }
            None => m.on_deadline(Instant::now()),
        };
        hook::ESCAPE_WANTED.store(m.wants_escape(), std::sync::atomic::Ordering::Relaxed);
        match effect {
            None => {}
            Some(Effect::Arm { pressed_at }) => engine.send(engine::Cmd::Prepare { pressed_at }),
            Some(Effect::Disarm) => engine.send(engine::Cmd::Unprepare),
            Some(Effect::Start { pressed_at }) => {
                let now = Instant::now();
                log::info!("recording (threshold reached {:?} after key-down)", now - pressed_at);
                tray::set_state(TrayState::Recording);
                engine.send(engine::Cmd::Begin { pressed_at, started_at: now });
            }
            Some(Effect::Stop { released_at }) => {
                // Abort any running preview before the final transcript.
                engine.preview_cancel.cancel();
                engine.send(engine::Cmd::Finish { released_at });
                tray::set_state(TrayState::Busy);
                overlay::transcribing();
            }
            Some(Effect::Cancel) => {
                engine.preview_cancel.cancel();
                engine.send(engine::Cmd::Cancel);
                tray::set_state(TrayState::Idle);
                overlay::hide();
                log::info!("cancelled");
            }
            Some(Effect::Submit { released_at }) => {
                engine.send(engine::Cmd::Unprepare);
                let waited = input::wait_trigger_released(Duration::from_secs(1));
                let app = input::foreground_app();
                let result = input::enter();
                let latency = released_at.elapsed();
                match result {
                    Ok(()) => log::info!(
                        "tap -> Enter in {:.1} ms (waited {:.1} ms for keys) app {app:?}",
                        latency.as_secs_f64() * 1000.0,
                        waited.as_secs_f64() * 1000.0
                    ),
                    Err(e) => log::error!("Enter: {e}"),
                }
                stats.enter(released_at, app, latency.as_secs_f64() * 1000.0, waited.as_secs_f64() * 1000.0);
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    logger::init();
    if args.len() > 1 {
        let code = bench::main(&args[1..]);
        log::logger().flush();
        std::process::exit(code);
    }

    // Started by an update: the old process is still shutting down.
    let updated_from = std::env::var(update::RESTART_ENV).ok();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !os::single_instance() {
        if updated_from.is_none() || Instant::now() > deadline {
            log::info!("already running");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let t0 = Instant::now();
    log::info!("chatty {} starting ({})", env!("CARGO_PKG_VERSION"), paths::exe_dir().display());
    if let Some(v) = &updated_from {
        log::info!("updated from {v}");
    }

    let cfg_path = config::path();
    let cfg = config::Shared::new(cfg_path.clone(), config::load_or_create(&cfg_path));
    log::info!("config {}", cfg_path.display());

    transcribe_cpp::init_logging();
    if let Err(e) = transcribe_cpp::init_backends_default() {
        log::error!("transcribe backends: {e}");
    }
    for d in transcribe_cpp::devices() {
        log::info!("device {} ({:?}): {}", d.name, d.device_type, d.description.trim());
    }

    overlay::ENABLED.store(cfg.get().overlay, std::sync::atomic::Ordering::Relaxed);
    let stats = stats::spawn_writer(cfg.clone());
    let (audio_ctl, capture) = audio::spawn();
    let (coord_tx, coord_rx) = mpsc::channel::<KeyEvent>();
    let engine = engine::spawn(cfg.clone(), coord_tx.clone(), stats.clone(), audio_ctl.clone(), capture);
    logi::start(coord_tx.clone(), cfg.get().mouse_button);
    hook::set_trigger(&cfg.get().trigger);
    hook::start(coord_tx);
    {
        let (engine, cfg, stats) = (engine.clone(), cfg.clone(), stats.clone());
        std::thread::Builder::new()
            .name("coordinator".into())
            .spawn(move || coordinate(coord_rx, engine, cfg, stats))
            .expect("spawn coordinator");
    }
    {
        let engine = engine.clone();
        let audio_ctl = audio_ctl.clone();
        config::watch(cfg.clone(), move |old, new| {
            if old.microphone != new.microphone {
                audio_ctl.close();
            }
            if old.autostart != new.autostart {
                os::set_autostart(new.autostart);
            }
            overlay::ENABLED.store(new.overlay, std::sync::atomic::Ordering::Relaxed);
            if old.font != new.font {
                ui::gfx::set_font(&new.font);
                ui::notify();
            }
            if old.trigger != new.trigger {
                hook::set_trigger(&new.trigger);
            }
            if old.mouse_button != new.mouse_button {
                logi::set_enabled(new.mouse_button);
            }
            if old.update_channel != new.update_channel {
                update::check_now();
            }
            engine.send(engine::Cmd::Config(std::sync::Arc::new(new.clone())));
            tray::set_tooltip("");
        });
    }
    os::set_autostart(cfg.get().autostart);
    os::run(cfg, engine, updated_from.is_some(), t0);
}
