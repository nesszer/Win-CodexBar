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

/// Stores the flyout origin, keeping the other entries in the file.
pub fn save(x: f32, y: f32) -> Result<(), String> {
    let mut file = load_file();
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
    save_file(&file)
}

/// Removes the stored flyout origin. Nothing stored is not an error.
pub fn clear() -> Result<(), String> {
    let mut file = load_file();
    if file.entries.remove(FLYOUT_KEY).is_none() {
        return Ok(());
    }
    file.version = GEOMETRY_VERSION;
    save_file(&file)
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

/// The work area that holds most of `panel`. Ties go to the nearer centre, as in
/// Tauri's `best_work_area`. None when there are no areas.
pub fn best_work_area(areas: &[Rect], panel: Rect) -> Option<Rect> {
    let mut best: Option<(Rect, f32, f32)> = None;
    for area in areas {
        let overlap = panel.overlap_area(area);
        let dist = panel.center_distance(area);
        let better = match best {
            None => true,
            Some((_, best_overlap, best_dist)) => {
                overlap > best_overlap || (overlap == best_overlap && dist < best_dist)
            }
        };
        if better {
            best = Some((*area, overlap, dist));
        }
    }
    best.map(|(area, _, _)| area)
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

/// Where a panel of `size` opens at a stored origin: clamped into the display it
/// mostly covers. None when no display is known.
pub fn placed_origin(stored: (f32, f32), size: (f32, f32), areas: &[Rect]) -> Option<(f32, f32)> {
    let panel = Rect {
        x: stored.0,
        y: stored.1,
        w: size.0,
        h: size.1,
    };
    let area = best_work_area(areas, panel)?;
    Some(clamp_into(stored, size, area))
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
        if self.last == Some(origin) {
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

/// The top edge after a resize from `old_h` to `new_h`. A panel that opens above the
/// tray grows upward, so its bottom edge (the tray side) stays where it was.
pub fn reanchored_y(old_y: f32, old_h: f32, new_h: f32, grows_up: bool) -> f32 {
    if grows_up {
        old_y + old_h - new_h
    } else {
        old_y
    }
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
        assert_eq!(best_work_area(&[left, right], panel), Some(right));
        assert_eq!(best_work_area(&[], panel), None);
    }

    #[test]
    fn placed_origin_needs_a_known_display() {
        assert_eq!(placed_origin((10.0, 10.0), (300.0, 400.0), &[]), None);
        assert_eq!(
            placed_origin((10.0, 10.0), (300.0, 400.0), &[SCREEN]),
            Some((10.0, 10.0))
        );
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

    #[test]
    fn reanchor_keeps_the_tray_side_edge() {
        // Grows upward: bottom stays at 800 (500 + 300).
        assert_eq!(reanchored_y(500.0, 300.0, 400.0, true), 400.0);
        // Shrinks upward: bottom stays at 800, so the top moves down to 600.
        assert_eq!(reanchored_y(500.0, 300.0, 200.0, true), 600.0);
        // Opens below the tray: the top edge is the anchor, so it stays.
        assert_eq!(reanchored_y(500.0, 300.0, 400.0, false), 500.0);
    }
}
