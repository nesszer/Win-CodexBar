//! The global shortcut (settings `global_shortcut`, default Ctrl+Shift+U)
//! toggles the flyout like a left click on the tray icon, as the Tauri
//! shell's shortcut_bridge does. Uses the same global-hotkey crate the Tauri
//! global-shortcut plugin wraps.

use futures::StreamExt;
use futures::channel::mpsc;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::{App, Global};

struct Registered {
    manager: GlobalHotKeyManager,
    hotkey: Option<HotKey>,
}
impl Global for Registered {}

/// shortcut_bridge::KEY_ALIASES.
fn parse_key(key: &str) -> Option<Code> {
    Some(match key {
        "a" => Code::KeyA,
        "b" => Code::KeyB,
        "c" => Code::KeyC,
        "d" => Code::KeyD,
        "e" => Code::KeyE,
        "f" => Code::KeyF,
        "g" => Code::KeyG,
        "h" => Code::KeyH,
        "i" => Code::KeyI,
        "j" => Code::KeyJ,
        "k" => Code::KeyK,
        "l" => Code::KeyL,
        "m" => Code::KeyM,
        "n" => Code::KeyN,
        "o" => Code::KeyO,
        "p" => Code::KeyP,
        "q" => Code::KeyQ,
        "r" => Code::KeyR,
        "s" => Code::KeyS,
        "t" => Code::KeyT,
        "u" => Code::KeyU,
        "v" => Code::KeyV,
        "w" => Code::KeyW,
        "x" => Code::KeyX,
        "y" => Code::KeyY,
        "z" => Code::KeyZ,
        "0" => Code::Digit0,
        "1" => Code::Digit1,
        "2" => Code::Digit2,
        "3" => Code::Digit3,
        "4" => Code::Digit4,
        "5" => Code::Digit5,
        "6" => Code::Digit6,
        "7" => Code::Digit7,
        "8" => Code::Digit8,
        "9" => Code::Digit9,
        "f1" => Code::F1,
        "f2" => Code::F2,
        "f3" => Code::F3,
        "f4" => Code::F4,
        "f5" => Code::F5,
        "f6" => Code::F6,
        "f7" => Code::F7,
        "f8" => Code::F8,
        "f9" => Code::F9,
        "f10" => Code::F10,
        "f11" => Code::F11,
        "f12" => Code::F12,
        "space" => Code::Space,
        "enter" | "return" => Code::Enter,
        "escape" | "esc" => Code::Escape,
        "tab" => Code::Tab,
        _ => return None,
    })
}

/// "Ctrl+Shift+U" -> HotKey, with shortcut_bridge::parse_shortcut's rules:
/// unknown parts are ignored, the last key wins, modifiers are optional.
pub fn parse(s: &str) -> Option<HotKey> {
    let mut mods = Modifiers::empty();
    let mut key = None;
    for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "shift" => mods |= Modifiers::SHIFT,
            "alt" => mods |= Modifiers::ALT,
            "super" | "win" | "meta" => mods |= Modifiers::SUPER,
            other => {
                if let Some(code) = parse_key(other) {
                    key = Some(code);
                }
            }
        }
    }
    Some(HotKey::new((!mods.is_empty()).then_some(mods), key?))
}

/// Register the saved shortcut, replacing the one registered before. An
/// empty shortcut registers nothing; a bad or taken one returns its error.
pub fn install(cx: &mut App) -> Result<(), String> {
    let shortcut = codexbar::settings::Settings::load().global_shortcut;
    if !cx.has_global::<Registered>() {
        let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        cx.set_global(Registered {
            manager,
            hotkey: None,
        });
    }
    let registered = cx.global_mut::<Registered>();
    if let Some(old) = registered.hotkey.take() {
        let _ = registered.manager.unregister(old);
    }
    GlobalHotKeyEvent::set_event_handler(None::<fn(GlobalHotKeyEvent)>);
    if shortcut.trim().is_empty() {
        return Ok(());
    }
    let hotkey = parse(&shortcut).ok_or_else(|| format!("Can't parse shortcut {shortcut:?}"))?;
    registered
        .manager
        .register(hotkey)
        .map_err(|e| format!("Can't register {shortcut}: {e}"))?;
    registered.hotkey = Some(hotkey);
    let id = hotkey.id();
    eprintln!("hotkey: registered {shortcut:?} id {id}");
    let (tx, mut rx) = mpsc::unbounded::<()>();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.id == id && e.state == HotKeyState::Pressed {
            let _ = tx.unbounded_send(());
        }
    }));
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            eprintln!("hotkey: pressed");
            cx.update(|cx| crate::toggle_flyout(None, cx));
        }
    })
    .detach();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_settings_shortcuts() {
        let h = parse("Ctrl+Shift+U").unwrap();
        assert_eq!(
            h,
            HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyU)
        );
        assert_eq!(parse("alt+f5").unwrap().key, Code::F5);
        assert_eq!(parse("Win+3").unwrap().key, Code::Digit3);
        assert_eq!(parse("U").unwrap(), HotKey::new(None, Code::KeyU));
        assert_eq!(parse("Ctrl+U+I").unwrap().key, Code::KeyI, "last key wins");
        assert_eq!(
            parse("Ctrl+Nope+K").unwrap().key,
            Code::KeyK,
            "unknown parts ignored"
        );
        assert!(parse("Ctrl+Shift").is_none());
    }
}
