//! The tray panel's stored position, used while Settings > Menu "Movable panel"
//! is on (Tauri's `settings.tray_panel_movable`).
//!
//! Ported: the position is kept in the shared `window_geometry.json` (version 1,
//! Tauri's geometry store) under its own `flyout_gpui` key: GPUI positions are
//! logical pixels and Tauri's `flyout` entry is physical, so sharing one key would
//! misplace the panel on a scaled display. It is clamped into the display work area
//! (taskbar excluded) that holds most of the panel, with an 8 px margin (Tauri's
//! `clamp_position_to_work_area`). A move is saved after the window settles (3 s)
//! and stops moving (500 ms debounce), as the float bar does.
//! Not ported: Tauri's Win32 WM_EXITSIZEMOVE hook (GPUI saves on a bounds change instead).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Tauri's geometry file name, inside the settings directory.
const GEOMETRY_FILE: &str = "window_geometry.json";
/// Tauri's `GEOMETRY_VERSION`.
const GEOMETRY_VERSION: u32 = 1;
/// The entry key the flyout uses in the geometry file.
const FLYOUT_KEY: &str = "flyout_gpui";
/// The entry key for the flyout display's monitor origin.
const DISPLAY_KEY: &str = "flyout_gpui_display";
/// Set once the Tauri geometry has been imported.
const IMPORT_MARKER: &str = "gpui_imported";
/// Keeps the panel this far from the edges of its display (Tauri's `MARGIN`).
const MARGIN: f32 = 8.0;
/// Moves within this time of opening are the window settling, not the user.
pub const SETTLE: Duration = Duration::from_secs(3);
/// Waits this long after the last move before writing the file.
pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct StoredGeometry {
    x: i32,
    y: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
}

#[derive(Default, Serialize, Deserialize)]
struct GeometryFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, StoredGeometry>,
}

/// Beside the settings file, so a `CODEXBAR_CONFIG` proof run keeps it out of
/// the real profile.
pub(crate) fn file_path() -> Option<PathBuf> {
    codexbar::settings::config_store_dir().map(|dir| dir.join(GEOMETRY_FILE))
}

/// Reads the whole file; a missing or unreadable file reads as empty, as in Tauri.
fn load_file() -> GeometryFile {
    file_path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_file(file: &GeometryFile) -> Result<(), String> {
    let path = file_path().ok_or("no settings directory")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec_pretty(file).map_err(|e| e.to_string())?;
    codexbar::atomic_file::write_atomic(&path, &body).map_err(|e| format!("{e:#}"))
}

/// The stored flyout origin in logical pixels, if the user has moved the panel.
pub fn stored() -> Option<(f32, f32)> {
    let entry = load_file().entries.get(FLYOUT_KEY).copied()?;
    Some((entry.x as f32, entry.y as f32))
}

/// The stored flyout display's monitor origin in physical pixels, if any.
pub fn stored_display() -> Option<(i32, i32)> {
    let entry = load_file().entries.get(DISPLAY_KEY).copied()?;
    Some((entry.x, entry.y))
}

fn set_flyout_entry(file: &mut GeometryFile, x: f32, y: f32, display: Option<(i32, i32)>) {
    file.version = GEOMETRY_VERSION;
    file.entries.insert(
        FLYOUT_KEY.to_string(),
        StoredGeometry {
            x: x.round() as i32,
            y: y.round() as i32,
            width: None,
            height: None,
        },
    );
    match display {
        Some((dx, dy)) => {
            file.entries.insert(
                DISPLAY_KEY.to_string(),
                StoredGeometry {
                    x: dx,
                    y: dy,
                    width: None,
                    height: None,
                },
            );
        }
        None => {
            file.entries.remove(DISPLAY_KEY);
        }
    }
}

fn clear_flyout_entry(file: &mut GeometryFile) -> bool {
    let removed = file.entries.remove(FLYOUT_KEY).is_some();
    let removed_display = file.entries.remove(DISPLAY_KEY).is_some();
    if removed || removed_display {
        file.version = GEOMETRY_VERSION;
    }
    removed || removed_display
}

/// Stores the flyout origin and display origin, keeping the other entries in the file.
pub fn save(x: f32, y: f32, display: Option<(i32, i32)>) -> Result<(), String> {
    let mut file = load_file();
    set_flyout_entry(&mut file, x, y, display);
    save_file(&file)
}

/// Removes the stored flyout origin and display. Nothing stored is not an error.
pub fn clear() -> Result<(), String> {
    let mut file = load_file();
    if !clear_flyout_entry(&mut file) {
        return Ok(());
    }
    save_file(&file)
}

/// Converts the Tauri `flyout` entry (physical pixels) to `flyout_gpui` (logical)
/// once, returning the saved float bar position when it is on-screen. The marker is
/// set only when the flyout needs no later retry.
fn plan_import(
    f: &mut GeometryFile,
    scale_at: impl Fn(i32, i32) -> Option<f32>,
) -> Option<Option<(f32, f32)>> {
    if f.entries.contains_key(IMPORT_MARKER) {
        return None;
    }
    if f.version < 1 {
        for e in f.entries.values_mut() {
            e.width = None;
            e.height = None;
        }
    }
    if !f.entries.contains_key(FLYOUT_KEY)
        && let Some(old) = f.entries.get("flyout").copied()
        && let Some(s) = scale_at(old.x, old.y)
    {
        f.entries.insert(
            FLYOUT_KEY.into(),
            StoredGeometry {
                x: (old.x as f32 / s).round() as i32,
                y: (old.y as f32 / s).round() as i32,
                width: None,
                height: None,
            },
        );
    }
    let bar = f
        .entries
        .get("floatbar")
        .filter(|e| e.x > -10_000 && e.y > -10_000)
        .map(|e| (e.x as f32, e.y as f32));
    // An unknown display scale leaves the flyout for the next launch.
    if f.entries.contains_key(FLYOUT_KEY) || !f.entries.contains_key("flyout") {
        f.entries.insert(
            IMPORT_MARKER.into(),
            StoredGeometry {
                x: 0,
                y: 0,
                width: None,
                height: None,
            },
        );
    }
    f.version = GEOMETRY_VERSION;
    Some(bar)
}

/// Imports the Tauri geometry once on launch.
#[cfg(windows)]
pub fn import_tauri() {
    let Some(bytes) = file_path().and_then(|p| std::fs::read(p).ok()) else {
        return;
    };
    let Ok(mut f) = serde_json::from_slice::<GeometryFile>(&bytes) else {
        return;
    };
    let Some(bar) = plan_import(&mut f, scale_at) else {
        return;
    };
    if let Some((x, y)) = bar
        && crate::floatbar::saved_path().is_some_and(|p| !p.exists())
        && !crate::floatbar::save_saved(x, y)
    {
        // Not written, so the next launch tries again.
        f.entries.remove(IMPORT_MARKER);
    }
    let _ = save_file(&f);
}

/// The scale factor of the display nearest a physical pixel point. Tauri saves
/// the raw corner, which may be off-screen; `placed_origin` clamps it on open.
#[cfg(windows)]
fn scale_at(x: i32, y: i32) -> Option<f32> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    let m = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    if m.is_invalid() {
        return None;
    }
    let (mut dx, mut dy) = (0u32, 0u32);
    unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.ok()?;
    Some(dx as f32 / 96.0)
}

/// A display work area or a panel rectangle, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn overlap_area(&self, other: &Rect) -> f32 {
        let w = self.right().min(other.right()) - self.x.max(other.x);
        let h = self.bottom().min(other.bottom()) - self.y.max(other.y);
        if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
    }

    fn center_distance(&self, other: &Rect) -> f32 {
        let (ax, ay) = (self.x + self.w / 2.0, self.y + self.h / 2.0);
        let (bx, by) = (other.x + other.w / 2.0, other.y + other.h / 2.0);
        ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt()
    }
}

/// The index of the work area that holds most of `panel`. Ties go to the nearer centre, as in
/// Tauri's `best_work_area`. None when there are no areas.
pub fn best_work_area(areas: &[Rect], panel: Rect) -> Option<usize> {
    let mut best: Option<(usize, f32, f32)> = None;
    for (index, area) in areas.iter().enumerate() {
        let overlap = panel.overlap_area(area);
        let dist = panel.center_distance(area);
        let better = match best {
            None => true,
            Some((_, best_overlap, best_dist)) => {
                overlap > best_overlap || (overlap == best_overlap && dist < best_dist)
            }
        };
        if better {
            best = Some((index, overlap, dist));
        }
    }
    best.map(|(index, _, _)| index)
}

/// Moves `stored` so a panel of `size` lies inside `area`, keeping `MARGIN` from
/// its edges. A panel larger than the area pins to the area's top-left corner.
pub fn clamp_into(stored: (f32, f32), size: (f32, f32), area: Rect) -> (f32, f32) {
    let min_x = area.x + MARGIN;
    let min_y = area.y + MARGIN;
    let max_x = (area.right() - size.0 - MARGIN).max(min_x);
    let max_y = (area.bottom() - size.1 - MARGIN).max(min_y);
    (stored.0.clamp(min_x, max_x), stored.1.clamp(min_y, max_y))
}

/// Turns the user's drags into saves. Moves inside `SETTLE` of opening only record
/// the origin. A later move returns a ticket; the save runs only if no newer move
/// has taken a newer ticket by then.
#[derive(Default)]
pub struct MoveTracker {
    last: Option<(f32, f32)>,
    save_gen: u64,
}

impl MoveTracker {
    pub fn moved(&mut self, origin: (f32, f32), since_open: Duration) -> Option<u64> {
        if since_open < SETTLE {
            self.last = Some(origin);
            return None;
        }
        if let Some((x, y)) = self.last
            && (x - origin.0).abs() < 0.5
            && (y - origin.1).abs() < 0.5
        {
            return None;
        }
        self.last = Some(origin);
        self.save_gen += 1;
        Some(self.save_gen)
    }

    pub fn is_current(&self, ticket: u64) -> bool {
        self.save_gen == ticket
    }
}

/// Holds off blur dismiss for this long after a drag starts (Tauri's gesture guard cap).
pub const GESTURE_GUARD: Duration = Duration::from_secs(15);

/// Whether a drag that began at `began` still suppresses blur dismiss at `now`.
pub fn gesture_guard_active(began: Option<Instant>, now: Instant) -> bool {
    began.is_some_and(|b| now.duration_since(b) < GESTURE_GUARD)
}

/// The top edge after a resize to `new_h`. A panel that opens above the tray grows
/// upward, so its `bottom` edge (the tray side) stays where it was.
pub fn reanchored_y(old_y: f32, bottom: f32, new_h: f32, grows_up: bool) -> f32 {
    if grows_up { bottom - new_h } else { old_y }
}

/// One display's physical rectangle and scale, with its work area in screen units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayInfo {
    /// Full monitor rectangle in physical pixels.
    pub physical: Rect,
    /// DPI scale factor (1.0 = 100%).
    pub scale: f32,
    /// Work area (taskbar excluded) in screen units.
    pub work: Rect,
}

/// The display chosen for the tray panel, the anchor converted to that display's
/// screen units, and whether the panel opens upward.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrayTarget {
    pub display: usize,
    pub anchor: Option<Rect>,
    pub grows_up: bool,
}

fn holds_point(r: &Rect, x: f32, y: f32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

fn nearest_distance(r: &Rect, x: f32, y: f32) -> f32 {
    let dx = if x < r.x {
        r.x - x
    } else if x > r.x + r.w {
        x - (r.x + r.w)
    } else {
        0.0
    };
    let dy = if y < r.y {
        r.y - y
    } else if y > r.y + r.h {
        y - (r.y + r.h)
    } else {
        0.0
    };
    dx * dx + dy * dy
}

fn safe_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// Chooses the display from the tray icon's physical centre first, then converts
/// the anchor to that display's screen units. The same display decides the height
/// limit, placement and whether the panel opens upward. Displays whose screen-unit
/// rectangles overlap still pick the one that physically holds the icon.
pub fn tray_target(
    displays: &[DisplayInfo],
    anchor: Option<Rect>,
    primary: Option<usize>,
) -> Option<TrayTarget> {
    if displays.is_empty() {
        return None;
    }
    let (display, anchor_screen) =
        match anchor {
            Some(a) => {
                let (x, y) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
                let display =
                    displays
                        .iter()
                        .position(|d| holds_point(&d.physical, x, y))
                        .or_else(|| {
                            displays
                                .iter()
                                .enumerate()
                                .min_by(|(_, a), (_, b)| {
                                    nearest_distance(&a.physical, x, y)
                                        .total_cmp(&nearest_distance(&b.physical, x, y))
                                })
                                .map(|(i, _)| i)
                        })?;
                let scale = safe_scale(displays[display].scale);
                let screen = Rect {
                    x: a.x / scale,
                    y: a.y / scale,
                    w: a.w / scale,
                    h: a.h / scale,
                };
                (display, Some(screen))
            }
            None => (primary.filter(|&i| i < displays.len())?, None),
        };
    let d = displays[display];
    let grows_up = match anchor_screen {
        Some(a) => a.y + a.h / 2.0 > d.work.y + d.work.h / 2.0,
        None => true,
    };
    Some(TrayTarget {
        display,
        anchor: anchor_screen,
        grows_up,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1000.0,
        h: 800.0,
    };

    #[test]
    fn clamp_pulls_an_offscreen_panel_back_with_margin() {
        assert_eq!(
            clamp_into((5000.0, 5000.0), (300.0, 400.0), SCREEN),
            (692.0, 392.0)
        );
        assert_eq!(
            clamp_into((-50.0, -50.0), (300.0, 400.0), SCREEN),
            (8.0, 8.0)
        );
    }

    #[test]
    fn clamp_pins_a_panel_bigger_than_its_area_to_the_corner() {
        let area = Rect {
            x: 100.0,
            y: 50.0,
            w: 200.0,
            h: 100.0,
        };
        assert_eq!(
            clamp_into((400.0, 400.0), (300.0, 300.0), area),
            (108.0, 58.0)
        );
    }

    #[test]
    fn best_work_area_picks_the_display_holding_most_of_the_panel() {
        let left = SCREEN;
        let right = Rect {
            x: 1000.0,
            ..SCREEN
        };
        // 100 px of the panel is on the left display and 200 px on the right.
        let panel = Rect {
            x: 900.0,
            y: 100.0,
            w: 300.0,
            h: 400.0,
        };
        assert_eq!(best_work_area(&[left, right], panel), Some(1));
        assert_eq!(best_work_area(&[], panel), None);
    }

    #[test]
    fn tracker_ignores_rounding_below_half_a_pixel() {
        let mut t = MoveTracker::default();
        assert_eq!(t.moved((100.0, 200.0), Duration::from_millis(100)), None);
        assert_eq!(
            t.moved((100.4, 199.6), Duration::from_secs(4)),
            None,
            "a rounding error must not be saved as a drag"
        );
        assert_eq!(t.moved((100.6, 200.0), Duration::from_secs(4)), Some(1));
    }

    #[test]
    fn tracker_skips_settling_repeats_and_saves_user_moves() {
        let mut t = MoveTracker::default();
        assert_eq!(t.moved((1.0, 1.0), Duration::from_millis(100)), None);
        assert_eq!(t.moved((1.0, 1.0), Duration::from_secs(4)), None);
        assert_eq!(t.moved((2.0, 2.0), Duration::from_secs(4)), Some(1));
        assert_eq!(t.moved((3.0, 3.0), Duration::from_secs(5)), Some(2));
        assert!(t.is_current(2));
        assert!(!t.is_current(1));
    }

    #[test]
    fn gesture_guard_holds_for_fifteen_seconds_only() {
        let began = Instant::now();
        assert!(!gesture_guard_active(None, began));
        assert!(gesture_guard_active(
            Some(began),
            began + Duration::from_secs(14)
        ));
        assert!(!gesture_guard_active(
            Some(began),
            began + Duration::from_secs(15)
        ));
    }

    fn entry(x: i32, y: i32) -> StoredGeometry {
        StoredGeometry {
            x,
            y,
            width: None,
            height: None,
        }
    }

    fn geo(version: u32, entries: &[(&str, StoredGeometry)]) -> GeometryFile {
        GeometryFile {
            version,
            entries: entries
                .iter()
                .map(|(key, value)| ((*key).to_string(), *value))
                .collect(),
        }
    }

    #[test]
    fn import_converts_tauri_flyout_at_display_scale() {
        let tauri = StoredGeometry {
            x: 150,
            y: 300,
            width: Some(10),
            height: Some(20),
        };
        let mut f = geo(1, &[("flyout", tauri)]);
        assert_eq!(plan_import(&mut f, |_, _| Some(1.5)), Some(None));
        assert_eq!(f.entries.get(FLYOUT_KEY), Some(&entry(100, 200)));
        assert_eq!(f.entries.get("flyout"), Some(&tauri));
        assert!(f.entries.contains_key(IMPORT_MARKER));
        assert_eq!(f.version, GEOMETRY_VERSION);
    }

    #[test]
    fn import_keeps_existing_gpui_flyout() {
        let mut f = geo(1, &[("flyout", entry(150, 300)), (FLYOUT_KEY, entry(5, 6))]);
        assert_eq!(plan_import(&mut f, |_, _| Some(1.5)), Some(None));
        assert_eq!(f.entries.get(FLYOUT_KEY), Some(&entry(5, 6)));
    }

    #[test]
    fn import_is_a_no_op_after_the_marker() {
        let mut f = geo(1, &[("floatbar", entry(10, 20))]);
        assert_eq!(
            plan_import(&mut f, |_, _| Some(1.0)),
            Some(Some((10.0, 20.0)))
        );
        let before = f.entries.clone();
        assert_eq!(plan_import(&mut f, |_, _| Some(1.0)), None);
        assert_eq!(f.entries, before);
    }

    #[test]
    fn import_leaves_other_tauri_entries_unchanged() {
        let floatbar = StoredGeometry {
            x: 12,
            y: 34,
            width: Some(300),
            height: Some(80),
        };
        let mut f = geo(
            1,
            &[
                ("floatbar", floatbar),
                ("settings", entry(7, 8)),
                ("flyout", entry(150, 300)),
            ],
        );
        assert_eq!(
            plan_import(&mut f, |_, _| Some(1.5)),
            Some(Some((12.0, 34.0)))
        );
        assert_eq!(f.entries.get("floatbar"), Some(&floatbar));
        assert_eq!(f.entries.get("settings"), Some(&entry(7, 8)));
    }

    #[test]
    fn import_clears_sizes_only_before_version_one() {
        let floatbar = StoredGeometry {
            x: 12,
            y: 34,
            width: Some(300),
            height: Some(80),
        };
        let mut f = geo(0, &[("floatbar", floatbar), ("settings", entry(7, 8))]);
        plan_import(&mut f, |_, _| Some(1.0));
        assert_eq!(
            f.entries.get("floatbar"),
            Some(&StoredGeometry {
                x: 12,
                y: 34,
                width: None,
                height: None,
            })
        );
        assert_eq!(f.entries.get("settings"), Some(&entry(7, 8)));
        assert_eq!(f.version, GEOMETRY_VERSION);
    }

    #[test]
    fn import_retries_flyout_after_an_unknown_display() {
        let mut f = geo(1, &[("flyout", entry(150, 300))]);
        assert_eq!(plan_import(&mut f, |_, _| None), Some(None));
        assert!(!f.entries.contains_key(FLYOUT_KEY));
        assert!(!f.entries.contains_key(IMPORT_MARKER));
        assert_eq!(f.version, GEOMETRY_VERSION);
        assert_eq!(plan_import(&mut f, |_, _| Some(1.5)), Some(None));
        assert_eq!(f.entries.get(FLYOUT_KEY), Some(&entry(100, 200)));
        assert!(f.entries.contains_key(IMPORT_MARKER));
    }

    #[test]
    fn geometry_entries_save_display_and_clear_both() {
        let mut f = geo(1, &[("floatbar", entry(12, 34))]);
        set_flyout_entry(&mut f, 10.4, 20.6, Some((1920, 0)));
        assert_eq!(f.entries.get(FLYOUT_KEY), Some(&entry(10, 21)));
        assert_eq!(f.entries.get(DISPLAY_KEY), Some(&entry(1920, 0)));
        set_flyout_entry(&mut f, 11.0, 22.0, None);
        assert_eq!(f.entries.get(FLYOUT_KEY), Some(&entry(11, 22)));
        assert!(!f.entries.contains_key(DISPLAY_KEY));
        assert_eq!(f.entries.get("floatbar"), Some(&entry(12, 34)));
        set_flyout_entry(&mut f, 11.0, 22.0, Some((0, 0)));
        assert!(clear_flyout_entry(&mut f));
        assert!(!f.entries.contains_key(FLYOUT_KEY));
        assert!(!f.entries.contains_key(DISPLAY_KEY));
        assert_eq!(f.entries.get("floatbar"), Some(&entry(12, 34)));
        assert!(!clear_flyout_entry(&mut f));
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    fn display(x: f32, y: f32, w: f32, h: f32, scale: f32, work: Rect) -> DisplayInfo {
        DisplayInfo {
            physical: Rect { x, y, w, h },
            scale,
            work,
        }
    }

    fn anchor(x: f32, y: f32) -> Rect {
        Rect {
            x,
            y,
            w: 32.0,
            h: 24.0,
        }
    }

    #[test]
    fn tray_target_converts_the_icon_on_a_scaled_display_to_its_right() {
        let primary = display(
            0.0,
            0.0,
            1920.0,
            1080.0,
            1.0,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1040.0,
            },
        );
        let secondary = display(
            1920.0,
            0.0,
            2560.0,
            1440.0,
            1.5,
            Rect {
                x: 1280.0,
                y: 0.0,
                w: 1706.6667,
                h: 920.0,
            },
        );
        let target =
            tray_target(&[primary, secondary], Some(anchor(4416.0, 1412.0)), Some(0)).unwrap();
        assert_eq!(target.display, 1);
        let a = target.anchor.unwrap();
        assert!(close(a.x, 2944.0), "anchor={a:?}");
        assert!(close(a.y, 1412.0 / 1.5), "anchor={a:?}");
        assert!(
            close(a.w, 32.0 / 1.5) && close(a.h, 24.0 / 1.5),
            "anchor={a:?}"
        );
        assert!(target.grows_up);
    }

    #[test]
    fn tray_target_grows_up_on_a_display_above_the_primary() {
        let primary = display(
            0.0,
            0.0,
            1920.0,
            1080.0,
            1.0,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1040.0,
            },
        );
        let above = display(
            0.0,
            -1080.0,
            1920.0,
            1080.0,
            1.0,
            Rect {
                x: 0.0,
                y: -1080.0,
                w: 1920.0,
                h: 1040.0,
            },
        );
        let target = tray_target(&[primary, above], Some(anchor(1700.0, -80.0)), Some(0)).unwrap();
        assert_eq!(target.display, 1);
        assert!(target.grows_up);
        let top = tray_target(&[primary, above], Some(anchor(1700.0, -1060.0)), Some(0)).unwrap();
        assert_eq!(top.display, 1);
        assert!(!top.grows_up);
    }

    #[test]
    fn tray_target_ignores_overlapping_screen_rects_in_both_list_orders() {
        let primary = display(
            0.0,
            0.0,
            1920.0,
            1080.0,
            1.0,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1040.0,
            },
        );
        let secondary = display(
            1920.0,
            0.0,
            2560.0,
            1440.0,
            1.5,
            Rect {
                x: 1280.0,
                y: 0.0,
                w: 1706.6667,
                h: 920.0,
            },
        );
        // 2500 / 1.5 = 1666.7, inside the primary's screen rect too.
        let a = anchor(2500.0, 1412.0);
        let first = tray_target(&[primary, secondary], Some(a), Some(0)).unwrap();
        let second = tray_target(&[secondary, primary], Some(a), Some(1)).unwrap();
        assert_eq!(first.display, 1);
        assert_eq!(second.display, 0);
        assert_eq!(first.anchor, second.anchor);
        assert!(first.anchor.unwrap().x > 1280.0 && first.anchor.unwrap().x < 1920.0);
        assert!(first.grows_up && second.grows_up);
    }

    #[test]
    fn tray_target_keeps_a_single_display_at_150_percent() {
        let only = display(
            0.0,
            0.0,
            2560.0,
            1440.0,
            1.5,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1706.6667,
                h: 920.0,
            },
        );
        let target = tray_target(&[only], Some(anchor(2400.0, 1380.0)), Some(0)).unwrap();
        assert_eq!(target.display, 0);
        let a = target.anchor.unwrap();
        assert!(close(a.x, 1600.0) && close(a.y, 920.0), "anchor={a:?}");
        assert!(target.grows_up);
    }

    #[test]
    fn tray_target_uses_a_safe_scale_and_the_work_area_midpoint() {
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(safe_scale(bad), 1.0);
        }
        assert_eq!(safe_scale(1.5), 1.5);

        // The work area's midpoint decides grows_up, not the physical rectangle.
        let d = display(
            0.0,
            0.0,
            1000.0,
            800.0,
            0.0,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 700.0,
            },
        );
        let above_mid = tray_target(&[d], Some(anchor(400.0, 600.0)), Some(0)).unwrap();
        assert!(above_mid.grows_up);
        let a = above_mid.anchor.unwrap();
        assert!(close(a.x, 400.0) && close(a.y, 600.0), "anchor={a:?}");
        let below_mid = tray_target(&[d], Some(anchor(400.0, 100.0)), Some(0)).unwrap();
        assert!(!below_mid.grows_up);
    }

    #[test]
    fn tray_target_uses_the_nearest_display_when_none_holds_the_icon() {
        let primary = display(
            0.0,
            0.0,
            1920.0,
            1080.0,
            1.0,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1040.0,
            },
        );
        let secondary = display(
            1920.0,
            0.0,
            2560.0,
            1440.0,
            1.5,
            Rect {
                x: 1280.0,
                y: 0.0,
                w: 1706.6667,
                h: 920.0,
            },
        );
        let target =
            tray_target(&[primary, secondary], Some(anchor(5000.0, 200.0)), Some(0)).unwrap();
        assert_eq!(target.display, 1);
        let none = tray_target(&[primary, secondary], None, Some(0)).unwrap();
        assert_eq!(none.display, 0);
        assert_eq!(none.anchor, None);
        assert!(none.grows_up);
    }

    #[test]
    fn reanchor_keeps_the_tray_side_edge() {
        // Grows upward: bottom stays at 800.
        assert_eq!(reanchored_y(500.0, 800.0, 400.0, true), 400.0);
        // Shrinks upward: bottom stays at 800, so the top moves down to 600.
        assert_eq!(reanchored_y(500.0, 800.0, 200.0, true), 600.0);
        // Opens below the tray: the top edge is the anchor, so it stays.
        assert_eq!(reanchored_y(500.0, 800.0, 400.0, false), 500.0);
    }
}
