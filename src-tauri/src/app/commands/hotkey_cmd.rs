use crate::app_state::SettingsState;
use crate::error::{AppError, AppResult};
use crate::global_state::HOTKEY_STRING;
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

const QUICK_PASTE_KEYS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];

fn is_win_v_hotkey(hotkey: &str) -> bool {
    let parts: Vec<String> = hotkey
        .split('+')
        .map(|p| p.trim().to_uppercase())
        .filter(|p| !p.is_empty())
        .collect();

    if parts.is_empty() {
        return false;
    }

    let mut has_win = false;
    let mut has_v = false;

    for part in &parts {
        match part.as_str() {
            "WIN" | "SUPER" | "COMMAND" | "META" => has_win = true,
            "V" => has_v = true,
            _ => return false,
        }
    }

    has_win && has_v
}

fn should_register_main_hotkey(hotkey: &str) -> bool {
    if hotkey.is_empty() {
        return false;
    }

    // Windows disables Explorer's Win+V handler before assigning it to TieZ.
    // On other platforms, avoid turning a migrated Win+V setting into
    // Command+V and intercepting the system paste shortcut.
    cfg!(target_os = "windows") || !is_win_v_hotkey(hotkey)
}

/// System editing shortcuts must never become TieZ global hotkeys: a
/// registered Ctrl+C swallows copy in every app (Ctrl+Shift+C still works,
/// which is how this presented). Covers user settings and plugin hotkeys.
fn is_system_edit_hotkey(hotkey: &str) -> bool {
    let parts: Vec<String> = hotkey
        .split('+')
        .map(|p| p.trim().to_uppercase())
        .filter(|p| !p.is_empty())
        .collect();
    let has_ctrl = parts
        .iter()
        .any(|p| matches!(p.as_str(), "CTRL" | "CONTROL" | "COMMAND" | "CMD" | "META"));
    let has_alt_or_win = parts
        .iter()
        .any(|p| matches!(p.as_str(), "ALT" | "OPTION" | "MENU" | "WIN" | "SUPER"));
    let Some(key) = parts.last() else { return false };
    has_ctrl
        && !has_alt_or_win
        && matches!(
            key.as_str(),
            "C" | "V" | "X" | "Z" | "Y" | "A" | "S" | "INSERT"
        )
}

fn parse_shortcut(hotkey: &str) -> Option<Shortcut> {
    if hotkey.is_empty()
        || hotkey.eq_ignore_ascii_case("MouseMiddle")
        || hotkey.eq_ignore_ascii_case("MButton")
    {
        return None;
    }

    // Token-wise so "win+c" works and a key name containing "Win" is untouched.
    let normalized = hotkey
        .split('+')
        .map(|part| match part.trim().to_ascii_lowercase().as_str() {
            "win" | "command" | "cmd" | "meta" => "Super".to_string(),
            _ => part.trim().to_string(),
        })
        .collect::<Vec<_>>()
        .join("+");
    normalized.parse::<Shortcut>().ok()
}

pub fn normalize_quick_paste_modifier(modifier: &str) -> String {
    match modifier.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" => "ctrl".to_string(),
        "alt" | "option" => "alt".to_string(),
        "shift" => "shift".to_string(),
        "win" | "command" | "meta" | "super" => "win".to_string(),
        _ => "disabled".to_string(),
    }
}

fn quick_paste_modifier_prefix(modifier: &str) -> Option<&'static str> {
    match normalize_quick_paste_modifier(modifier).as_str() {
        "ctrl" => Some("Ctrl"),
        "alt" => Some("Alt"),
        "shift" => Some("Shift"),
        "win" => Some("Super"),
        _ => None,
    }
}

fn quick_paste_shortcut(modifier: &str, index: usize) -> Option<Shortcut> {
    let prefix = quick_paste_modifier_prefix(modifier)?;
    let key = QUICK_PASTE_KEYS.get(index)?;
    parse_shortcut(&format!("{prefix}+{key}"))
}

pub fn quick_paste_index_from_shortcut(modifier: &str, shortcut: &Shortcut) -> Option<usize> {
    (0..QUICK_PASTE_KEYS.len()).find(|index| {
        quick_paste_shortcut(modifier, *index)
            .as_ref()
            .map(|candidate| candidate == shortcut)
            .unwrap_or(false)
    })
}

/// Shortcuts currently registered with the OS, keyed by their debug form.
/// Registration is incremental: the old unregister_all()+re-register left
/// every hotkey dead during the swap and, if one registration failed
/// (Win+V while Explorer still held it), silently lost it until restart.
static REGISTERED_SHORTCUTS: std::sync::Mutex<Vec<(String, Shortcut)>> =
    std::sync::Mutex::new(Vec::new());
static WIN_V_RETRY_ATTEMPTS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);
static WIN_V_RETRY_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Win+V takeover is two non-atomic steps (registry disables Explorer's
/// Win+V, TieZ registers its own). If registration loses the race, retry
/// a few times instead of leaving Win+V dead with no system fallback.
fn schedule_win_v_retry(app_handle: &AppHandle) {
    use std::sync::atomic::Ordering as AtomicOrdering;
    if WIN_V_RETRY_ATTEMPTS.load(AtomicOrdering::Relaxed) >= 5
        || WIN_V_RETRY_PENDING.swap(true, AtomicOrdering::Relaxed)
    {
        return;
    }
    let handle = app_handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(3));
        WIN_V_RETRY_PENDING.store(false, AtomicOrdering::Relaxed);
        WIN_V_RETRY_ATTEMPTS.fetch_add(1, AtomicOrdering::Relaxed);
        sync_registered_hotkeys_on_main_thread(&handle);
    });
}

pub fn sync_registered_hotkeys(app_handle: &AppHandle) -> AppResult<()> {
    let settings = app_handle.state::<SettingsState>();
    let main_hotkey = settings.main_hotkey.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    let sequential_hotkey = settings.sequential_paste_hotkey.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    let plain_hotkey = settings.plain_paste_hotkey.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    let search_hotkey = settings.search_hotkey.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    let quick_paste_modifier = settings.quick_paste_modifier.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    let sequential_mode = settings.sequential_mode.load(Ordering::Relaxed);

    // Desired set, in priority order. Duplicates (aliases like Alt+C vs
    // Option+C) are an error: only the first role would ever fire.
    let mut desired: Vec<(String, String, Shortcut)> = Vec::new();
    let mut seen = HashSet::new();
    let mut first_error: Option<AppError> = None;
    let mut want = |hotkey: &str| {
        if is_system_edit_hotkey(hotkey) {
            let err = AppError::Validation(format!(
                "快捷键 {hotkey} 是系统复制/粘贴等编辑快捷键，已拒绝注册，请换一组按键。"
            ));
            crate::error!(">>> [HOTKEY] {err}");
            first_error.get_or_insert(err);
            return;
        }
        match parse_shortcut(hotkey) {
            Some(shortcut) => {
                let key = format!("{shortcut:?}");
                if seen.insert(key.clone()) {
                    desired.push((key, hotkey.to_string(), shortcut));
                } else {
                    let err = AppError::Validation(format!(
                        "快捷键 {hotkey} 与另一个功能重复，请换一组按键。"
                    ));
                    crate::error!(">>> [HOTKEY] {err}");
                    first_error.get_or_insert(err);
                }
            }
            None => {
                let err = AppError::Validation(format!(
                    "快捷键格式不正确，请重新设置。\n当前：{hotkey}"
                ));
                crate::error!(">>> [HOTKEY] {err}");
                first_error.get_or_insert(err);
            }
        }
    };

    if should_register_main_hotkey(&main_hotkey) {
        want(&main_hotkey);
    }
    // Only bind sequential paste while the mode is enabled (#125).
    if sequential_mode && !sequential_hotkey.is_empty() {
        want(&sequential_hotkey);
    }
    for hotkey in [&plain_hotkey, &search_hotkey] {
        if !hotkey.is_empty() {
            want(hotkey);
        }
    }
    if let Some(prefix) = quick_paste_modifier_prefix(&quick_paste_modifier) {
        for key in QUICK_PASTE_KEYS {
            want(&format!("{prefix}+{key}"));
        }
    }
    // Plugin global hotkeys (TieZ.registerHotkey with { global: true }).
    let plugin_hotkeys = crate::app::commands::PLUGIN_HOTKEYS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    for (_key, combo) in &plugin_hotkeys {
        want(combo);
    }

    // Incremental diff: unregister only what is no longer wanted, register
    // only what is new. Existing hotkeys never go dead during a settings
    // change, and a failed registration keeps the rest working.
    let mut win_v_failed = false;
    {
        let mut current = REGISTERED_SHORTCUTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let desired_keys: HashSet<&str> =
            desired.iter().map(|(key, _, _)| key.as_str()).collect();
        current.retain(|(key, shortcut)| {
            if desired_keys.contains(key.as_str()) {
                true
            } else {
                let _ = app_handle.global_shortcut().unregister(shortcut.clone());
                false
            }
        });
        for (key, hotkey, shortcut) in &desired {
            if current.iter().any(|(existing, _)| existing == key) {
                continue;
            }
            match app_handle.global_shortcut().register(shortcut.clone()) {
                Ok(()) => current.push((key.clone(), shortcut.clone())),
                Err(e) => {
                    if is_win_v_hotkey(hotkey) {
                        win_v_failed = true;
                    }
                    let err = AppError::Internal(format!(
                        "快捷键设置失败，请换一组按键。\n当前：{hotkey}\n详情：{e}"
                    ));
                    crate::error!(">>> [HOTKEY] {err}");
                    first_error.get_or_insert(err);
                }
            }
        }
    }

    if win_v_failed {
        schedule_win_v_retry(app_handle);
    } else if first_error.is_none() {
        WIN_V_RETRY_ATTEMPTS.store(0, Ordering::Relaxed);
    }

    if let Some(err) = &first_error {
        // Startup, wake and background re-registration have no caller to
        // toast the error; without this the hotkey just silently does
        // nothing. Command callers also get the Err (frontend: listen for
        // this only for background failures, or dedupe the toast).
        let _ = app_handle.emit("hotkey-register-failed", err.to_string());
    }
    first_error.map_or(Ok(()), Err)
}

/// `sync_registered_hotkeys` for background threads. The shortcut plugin
/// holds its lock while it waits for the main thread, and the main thread
/// takes that lock to deliver a hotkey press, so a press at the wrong moment
/// froze both. On the main thread the two can't overlap.
pub fn sync_registered_hotkeys_on_main_thread(app_handle: &AppHandle) {
    let handle = app_handle.clone();
    let _ = app_handle.run_on_main_thread(move || {
        let _ = sync_registered_hotkeys(&handle);
    });
}

#[tauri::command]
pub fn register_hotkey(app_handle: AppHandle, hotkey: String) -> AppResult<()> {
    {
        let mut guard = HOTKEY_STRING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = hotkey.clone();
    }

    if let Some(settings) = app_handle.try_state::<SettingsState>() {
        let mut guard = settings.main_hotkey.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = hotkey.clone();
    }

    let result = sync_registered_hotkeys(&app_handle);
    // "Open TieZ" in the tray menu shows this hotkey.
    crate::app::tray::refresh(&app_handle);
    result
}

/// Shift alone (or no modifier) plus a key that types text: registered
/// globally it swallows that character in every app. Mirrors isTypingHotkey
/// in src/shared/lib/hotkeyKey.ts.
pub fn is_typing_hotkey(hotkey: &str) -> bool {
    let parts: Vec<String> = hotkey
        .split('+')
        .map(|p| p.trim().to_uppercase())
        .filter(|p| !p.is_empty())
        .collect();
    let Some(first) = parts.first() else { return false };
    if first == "MOUSEMIDDLE" || first == "MBUTTON" {
        return false;
    }
    const MODIFIERS: [&str; 10] =
        ["CTRL", "CONTROL", "ALT", "OPTION", "MENU", "WIN", "SUPER", "COMMAND", "CMD", "META"];
    if parts.iter().any(|p| MODIFIERS.contains(&p.as_str())) {
        return false;
    }
    let Some(key) = parts.iter().filter(|p| p.as_str() != "SHIFT").last() else { return false };
    let silent = (key.len() >= 2
        && key.starts_with('F')
        && key[1..].parse::<u8>().map_or(false, |n| (1..=24).contains(&n)))
        || matches!(
            key.as_str(),
            "ESC" | "ESCAPE" | "INSERT" | "DELETE" | "HOME" | "END" | "PAGEUP" | "PAGEDOWN"
                | "UP" | "DOWN" | "LEFT" | "RIGHT" | "ARROWUP" | "ARROWDOWN" | "ARROWLEFT"
                | "ARROWRIGHT" | "PRINTSCREEN" | "SCROLLLOCK" | "PAUSE" | "NUMLOCK"
        );
    !silent
}

#[tauri::command]
pub fn test_hotkey_available(app_handle: AppHandle, hotkey: String) -> AppResult<bool> {
    if hotkey.is_empty()
        || hotkey.eq_ignore_ascii_case("MouseMiddle")
        || hotkey.eq_ignore_ascii_case("MButton")
    {
        return Ok(true);
    }
    if is_typing_hotkey(&hotkey) {
        return Err(AppError::Validation(
            "快捷键需要包含 Ctrl、Option/Alt 或 Command/Win。".to_string(),
        ));
    }
    if is_system_edit_hotkey(&hotkey) {
        return Err(AppError::Validation(
            "这是系统复制/粘贴等编辑快捷键，不能设为 TieZ 快捷键，请换一组按键。".to_string(),
        ));
    }

    let shortcut = parse_shortcut(&hotkey)
        .ok_or_else(|| AppError::Validation("请重新设置快捷键组合。".to_string()))?;

    // Re-selecting a combo TieZ itself already holds is not "occupied by
    // another program" — and probing it by register/unregister would drop
    // the live registration.
    if let Some(settings) = app_handle.try_state::<SettingsState>() {
        let own = [
            settings.main_hotkey.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            settings.sequential_paste_hotkey.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            settings.plain_paste_hotkey.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            settings.search_hotkey.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        ];
        if own.iter().any(|own| parse_shortcut(own).as_ref() == Some(&shortcut)) {
            return Ok(true);
        }
        let modifier = settings.quick_paste_modifier.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if (0..QUICK_PASTE_KEYS.len())
            .any(|i| quick_paste_shortcut(&modifier, i).as_ref() == Some(&shortcut))
        {
            return Ok(true);
        }
    }

    match app_handle.global_shortcut().register(shortcut.clone()) {
        Ok(_) => {
            let _ = app_handle.global_shortcut().unregister(shortcut);
            Ok(true)
        }
        Err(e) => {
            let err_str = format!("{:?}", e);
            let user_msg = if err_str.contains("AlreadyRegistered") {
                "该快捷键已被其他程序占用".to_string()
            } else {
                "快捷键不可用".to_string()
            };
            Err(AppError::Internal(user_msg))
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn typing_hotkeys_are_refused() {
        for h in ["Shift+S", "Shift+1", "C", "Space"] {
            assert!(super::is_typing_hotkey(h), "{h}");
        }
        for h in ["Alt+C", "Command+Shift+V", "Ctrl+1", "F5", "Shift+F5", "MouseMiddle", ""] {
            assert!(!super::is_typing_hotkey(h), "{h}");
        }
    }

    #[test]
    fn system_edit_hotkeys_are_refused() {
        for h in ["Ctrl+C", "ctrl+v", "Ctrl+Shift+C", "Control+X", "Ctrl+Insert"] {
            assert!(super::is_system_edit_hotkey(h), "{h}");
        }
        for h in ["Alt+C", "Win+V", "Ctrl+Alt+C", "Ctrl+1", ""] {
            assert!(!super::is_system_edit_hotkey(h), "{h}");
        }
    }

    use super::{is_win_v_hotkey, should_register_main_hotkey};

    #[test]
    fn recognizes_win_v_aliases_without_extra_modifiers() {
        assert!(is_win_v_hotkey("Win+V"));
        assert!(is_win_v_hotkey("Super + v"));
        assert!(!is_win_v_hotkey("Ctrl+Win+V"));
        assert!(!is_win_v_hotkey("Win+C"));
    }

    #[test]
    fn win_modifier_is_case_insensitive() {
        assert!(super::parse_shortcut("win+c").is_some());
        assert!(super::parse_shortcut("Command+Shift+V").is_some());
        assert!(super::parse_shortcut("Alt+C").is_some());
    }

    #[test]
    fn registers_win_v_only_on_windows() {
        assert!(should_register_main_hotkey("Alt+C"));
        assert!(!should_register_main_hotkey(""));
        assert_eq!(
            should_register_main_hotkey("Win+V"),
            cfg!(target_os = "windows")
        );
    }
}
