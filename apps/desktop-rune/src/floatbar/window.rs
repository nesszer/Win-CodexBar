//! Window side of the float bar: opens it, keeps it in step with the settings,
//! and remembers where the user dragged it.

#![cfg_attr(not(windows), allow(dead_code))]

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use codexbar::atomic_file::write_atomic;
use codexbar::logging::settings_dir;
use codexbar::settings::Settings;
use rune::{AppHandle, WindowHandle, WindowOptions, WindowSpec};
use serde_json::Value;

use super::{FloatState, OPEN_SIZE, app_spec, model};

const POSITION_FILE: &str = "floatbar-position.json";
const SETTLE: Duration = Duration::from_secs(3);
const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(250);

static HANDLE: Mutex<Option<AppHandle<FloatState>>> = Mutex::new(None);
static OPEN: AtomicBool = AtomicBool::new(false);
static WATCH: Once = Once::new();

thread_local! {
    static WINDOW: RefCell<Option<WindowHandle>> = const { RefCell::new(None) };
    static TRACK: RefCell<Option<Track>> = const { RefCell::new(None) };
}

/// Opens, moves or closes the float bar to match the settings.
pub fn sync(settings: &Settings) {
    if !settings.float_bar_enabled {
        close();
        return;
    }
    if !is_open() {
        open(settings);
        return;
    }
    let Some(h) = handle() else {
        return;
    };
    let settings = settings.clone();
    h.update(move |state, _| {
        let click_through = settings.float_bar_click_through;
        if state.settings.float_bar_click_through != click_through {
            set_click_through(click_through);
        }
        state.settings = settings;
    });
}

/// Feeds the bar the live provider snapshots.
pub fn publish_providers(values: Vec<Value>) {
    if let Some(h) = handle() {
        h.update(move |s, _| s.providers = values);
    }
}

fn is_open() -> bool {
    OPEN.load(Ordering::SeqCst)
        && WINDOW.with(|w| w.borrow().as_ref().is_some_and(|w| !w.is_closed()))
}

/// The float bar's app with its window options; proof mode runs it as the main window.
pub fn app(settings: &Settings) -> rune::App<FloatState> {
    let (options, _) = window_options(settings);
    rune::App::new(app_spec())
        .windows_window(crate::shell::windows_options().no_activate(true))
        .window_options(options)
}

fn open(settings: &Settings) {
    let (options, at) = window_options(settings);
    let proof = crate::shell::proof_origin();
    let app = rune::App::new(app_spec())
        .windows_window(crate::shell::windows_options().no_activate(true));
    publish_handle(app.handle());
    let window = rune::open_window(WindowSpec::from_app(
        "floatbar",
        app.window_options(options),
    ));
    WINDOW.with(|w| *w.borrow_mut() = Some(window));
    TRACK.with(|t| *t.borrow_mut() = proof.is_none().then(|| Track::new(at)));
    OPEN.store(true, Ordering::SeqCst);
    WATCH.call_once(start_watch);
}

/// Borderless, transparent, always-on-top options at the proof, saved or centred origin.
fn window_options(settings: &Settings) -> (WindowOptions, (i32, i32)) {
    let displays = rune::displays();
    let primary = displays.iter().find(|d| d.primary);
    let scale = primary.map_or(1.0, |d| d.scale as f32);
    let bar = (OPEN_SIZE.0 * scale, OPEN_SIZE.1 * scale);
    let rects: Vec<(f32, f32, f32, f32)> = displays
        .iter()
        .map(|d| {
            (
                d.position.0 as f32,
                d.position.1 as f32,
                d.size.0 as f32,
                d.size.1 as f32,
            )
        })
        .collect();
    let centred = primary.map(|d| {
        (
            d.position.0 as f32 + (d.size.0 as f32 - bar.0) / 2.0,
            d.position.1 as f32 + 8.0 * scale,
        )
    });
    let proof = crate::shell::proof_origin();
    let at = proof.unwrap_or_else(|| {
        let (x, y) = saved_origin(&rects, bar).or(centred).unwrap_or((0.0, 0.0));
        (x.round() as i32, y.round() as i32)
    });

    let mut options = WindowOptions::default();
    options.transparent = true;
    options.borderless = true;
    options.always_on_top = true;
    options.click_through = settings.float_bar_click_through;
    options.position = Some(at);
    (options, at)
}

fn close() {
    if !OPEN.swap(false, Ordering::SeqCst) {
        return;
    }
    TRACK.with(|t| t.borrow_mut().take());
    if let Some(window) = WINDOW.with(|w| w.borrow_mut().take()) {
        window.close();
    }
    if let Ok(mut h) = HANDLE.lock() {
        *h = None;
    }
}

fn set_click_through(on: bool) {
    let result = WINDOW.with(|w| {
        w.borrow()
            .as_ref()
            .map(|window| window.set_click_through(on))
    });
    if let Some(Err(err)) = result {
        eprintln!("floatbar: click-through: {err}");
    }
}

fn saved_origin(rects: &[(f32, f32, f32, f32)], bar: (f32, f32)) -> Option<(f32, f32)> {
    load_saved().filter(|(x, y)| model::usable_on(*x, *y, bar.0, bar.1, rects))
}

fn load_saved() -> Option<(f32, f32)> {
    let raw = std::fs::read_to_string(settings_dir()?.join(POSITION_FILE)).ok()?;
    model::parse_saved(&raw)
}

fn save_position(at: (i32, i32)) {
    let Some(dir) = settings_dir() else {
        return;
    };
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!("floatbar: save position: {err}");
        return;
    }
    let bytes = serde_json::json!({ "x": at.0, "y": at.1 }).to_string();
    if let Err(err) = write_atomic(&dir.join(POSITION_FILE), bytes.as_bytes()) {
        eprintln!("floatbar: save position: {err:#}");
    }
}

/// Remembers a drag once the bar has stopped moving for SAVE_DEBOUNCE.
struct Track {
    opened_at: Instant,
    last: (i32, i32),
    changed_at: Instant,
    pending: bool,
}

impl Track {
    fn new(at: (i32, i32)) -> Self {
        let now = Instant::now();
        Self {
            opened_at: now,
            last: at,
            changed_at: now,
            pending: false,
        }
    }

    /// Returns the position to save, or None while the bar is still settling or moving.
    fn observe(&mut self, pos: (i32, i32), now: Instant) -> Option<(i32, i32)> {
        if now.duration_since(self.opened_at) < SETTLE {
            self.last = pos;
            return None;
        }
        if pos != self.last {
            self.last = pos;
            self.changed_at = now;
            self.pending = true;
        }
        if self.pending && now.duration_since(self.changed_at) >= SAVE_DEBOUNCE {
            self.pending = false;
            return Some(pos);
        }
        None
    }
}

/// Runs on the UI thread: reads the window's frame position and saves a finished drag.
fn tick() {
    let placed = WINDOW
        .with(|w| w.borrow().as_ref().and_then(|window| window.placement()))
        .map(|placement| placement.position);
    let Some(pos) = placed else {
        return;
    };
    let save = TRACK.with(|t| {
        t.borrow_mut()
            .as_mut()
            .and_then(|track| track.observe(pos, Instant::now()))
    });
    if let Some(at) = save {
        save_position(at);
    }
}

fn start_watch() {
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(POLL);
            if !OPEN.load(Ordering::SeqCst) {
                continue;
            }
            if let Some(h) = handle() {
                h.update(|_, _| tick());
            }
        }
    });
}

fn handle() -> Option<AppHandle<FloatState>> {
    HANDLE.lock().ok()?.clone()
}

fn publish_handle(handle: AppHandle<FloatState>) {
    if let Ok(mut slot) = HANDLE.lock() {
        *slot = Some(handle);
    }
}
