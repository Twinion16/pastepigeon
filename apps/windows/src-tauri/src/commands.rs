//! Tauri commands exposed to the frontend (`src/api.ts`).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use pigeon_core::history::HistoryFilter;
use pigeon_core::identity::Platform;
use pigeon_core::model::MAX_TEXT_BYTES;
use pigeon_core::sync::SensitivePolicy;
use pigeon_core::transfer::{OutgoingFile, MAX_FILE_BYTES};
use pigeon_core::{now_ms, DevicePermissions, PairingOffer};
use tauri::{AppHandle, Emitter, State};

use crate::dto::{HistoryDto, ReceivedFileDto, StatusDto, WebCandidateDto};
use crate::net;
use crate::state::{
    build_status, cancel_pending_pairing, ActiveOffer, AppState, LockExt, SessionCmd, ThemeSetting,
};

/// Web UI port must be `0` (disabled) or an unprivileged port in 1024–65535.
fn validate_web_port(port: u16) -> Result<u16, String> {
    if port == 0 || port >= 1024 {
        Ok(port)
    } else {
        Err("Web port must be 0 (disabled) or between 1024 and 65535.".into())
    }
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> Result<StatusDto, String> {
    Ok(build_status(&state))
}

#[tauri::command]
pub fn get_history(state: State<'_, AppState>) -> Result<Vec<HistoryDto>, String> {
    let entries = state
        .engine
        .lock_ok()
        .history()
        .search(&HistoryFilter::default());
    Ok(entries.iter().map(HistoryDto::from_entry).collect())
}

#[tauri::command]
pub fn update_profile(state: State<'_, AppState>, name: String) -> Result<StatusDto, String> {
    let new_name = {
        let mut identity = state.identity.lock_ok();
        identity.set_profile(name, Platform::Windows);
        identity.name.clone()
    };
    state.save_identity()?;
    state.engine.lock_ok().set_device_name(new_name);
    Ok(build_status(&state))
}

#[tauri::command]
pub fn set_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    sensitive_policy: String,
    retention_days: u32,
    web_enabled: Option<bool>,
    web_port: Option<u16>,
) -> Result<StatusDto, String> {
    let policy = match sensitive_policy.as_str() {
        "block" => SensitivePolicy::Block,
        "allow" => SensitivePolicy::Allow,
        other => return Err(format!("Unknown sensitive-content policy '{other}'.")),
    };
    if retention_days > 3650 {
        return Err("Retention must be between 0 and 3650 days.".into());
    }
    let web_changed = {
        let mut settings = state.settings.lock_ok();
        let new_web_enabled = web_enabled.unwrap_or(settings.web_enabled);
        let new_web_port = validate_web_port(web_port.unwrap_or(settings.web_port))?;
        let changed = new_web_enabled != settings.web_enabled || new_web_port != settings.web_port;
        settings.sensitive_policy = policy;
        settings.retention_days = retention_days;
        settings.web_enabled = new_web_enabled;
        settings.web_port = new_web_port;
        let _ = settings.sync_policy();
        changed
    };
    state.save_settings()?;
    let sync_policy = state.settings.lock_ok().sync_policy();
    // Applying the policy may trim history via retention or capacity limits.
    state.engine.lock_ok().set_policy(sync_policy);
    state.save_history()?;
    if web_changed {
        crate::web::restart_web_server(&app);
        // Refresh the open pairing QR so it reflects the new web URL.
        refresh_pairing_web(&state);
    }
    Ok(build_status(&state))
}

/// Pause or resume automatic clipboard capture/apply. Manual Quick send and
/// history stay available either way.
#[tauri::command]
pub fn set_sync_paused(state: State<'_, AppState>, paused: bool) -> Result<StatusDto, String> {
    state.settings.lock_ok().sync_paused = paused;
    state.save_settings()?;
    Ok(build_status(&state))
}

/// Persist the System / Light / Dark appearance preference in `settings.json`.
#[tauri::command]
pub fn set_theme(state: State<'_, AppState>, theme: String) -> Result<StatusDto, String> {
    let parsed = ThemeSetting::parse(&theme)
        .ok_or_else(|| "Theme must be system, light or dark.".to_string())?;
    state.settings.lock_ok().theme = parsed;
    state.save_settings()?;
    Ok(build_status(&state))
}

#[tauri::command]
pub fn set_auto_reconnect(state: State<'_, AppState>, enabled: bool) -> Result<StatusDto, String> {
    state.settings.lock_ok().auto_reconnect = enabled;
    state.save_settings()?;
    Ok(build_status(&state))
}

/// Enable or disable LAN discovery (answering probes for this PC and probing
/// for trusted devices).
#[tauri::command]
pub fn set_lan_discovery(state: State<'_, AppState>, enabled: bool) -> Result<StatusDto, String> {
    state.settings.lock_ok().lan_discovery = enabled;
    state.save_settings()?;
    Ok(build_status(&state))
}

/// Add or remove the per-user Windows startup entry. The entry starts the app
/// hidden in the tray (`--hidden`).
#[tauri::command]
pub fn set_autostart(state: State<'_, AppState>, enabled: bool) -> Result<StatusDto, String> {
    crate::autostart::set_enabled(enabled)?;
    Ok(build_status(&state))
}

fn web_pairing_for_uri(state: &AppState, uri: &str) -> Vec<WebCandidateDto> {
    let bases = state.web.lock_ok().urls.clone();
    let encoded = URL_SAFE_NO_PAD.encode(uri.as_bytes());
    bases
        .into_iter()
        .map(|base| {
            let url = format!("{}/#pair={encoded}", base.trim_end_matches('/'));
            let qr_svg = make_qr_svg(&url).ok();
            WebCandidateDto { url, qr_svg }
        })
        .collect()
}

fn refresh_pairing_web(state: &AppState) {
    let mut guard = state.pairing.lock_ok();
    if let Some(active) = guard.as_mut() {
        active.web_candidates = web_pairing_for_uri(state, &active.uri);
    }
}

#[tauri::command]
pub fn open_pairing(
    state: State<'_, AppState>,
    ttl_secs: Option<u64>,
) -> Result<StatusDto, String> {
    let listen = state.listen.lock_ok().clone();
    let Some(local_addr) = listen.local_addr else {
        return Err(listen.error.unwrap_or_else(|| {
            "PastePigeon is not listening for connections on this PC.".to_string()
        }));
    };
    if local_addr.port() == 0 {
        return Err("PastePigeon has no listening port.".into());
    }

    let ttl_secs = ttl_secs.unwrap_or(300).clamp(30, 3600);
    let identity = state.identity.lock_ok().clone();
    let host = net::advertised_addr(local_addr.port());
    let offer = PairingOffer::new(&identity, host, ttl_secs.saturating_mul(1000), now_ms())
        .map_err(|e| format!("Could not create a pairing window: {e}"))?;
    let uri = offer
        .uri()
        .map_err(|e| format!("Could not create a pairing link: {e}"))?
        .to_uri();
    let qr_svg = make_qr_svg(&uri)?;
    let web_candidates = web_pairing_for_uri(&state, &uri);

    // Replacing a window invalidates prompts from the previous one.
    cancel_pending_pairing(&state);
    *state.pairing.lock_ok() = Some(ActiveOffer {
        offer,
        uri,
        qr_svg,
        web_candidates,
    });
    Ok(build_status(&state))
}

#[tauri::command]
pub fn close_pairing(state: State<'_, AppState>) -> Result<StatusDto, String> {
    *state.pairing.lock_ok() = None;
    cancel_pending_pairing(&state);
    Ok(build_status(&state))
}

#[tauri::command]
pub fn respond_pairing(state: State<'_, AppState>, id: u64, approve: bool) -> Result<(), String> {
    let sender = state.pending_pairing.lock_ok().remove(&id);
    match sender {
        Some(tx) => tx
            .send(approve)
            .map_err(|_| "This pairing request is no longer active.".to_string()),
        None => Err("This pairing request is no longer active.".to_string()),
    }
}

#[tauri::command]
pub fn history_action(
    state: State<'_, AppState>,
    action: String,
    id: Option<String>,
    flag: Option<bool>,
    value: Option<String>,
) -> Result<StatusDto, String> {
    if action == "copy" {
        let id = require_id(&id)?;
        copy_item_to_clipboard(&state, &id)?;
        return Ok(build_status(&state));
    }

    if action == "clear_unpinned" {
        state.engine.lock_ok().history_mut().clear_unpinned();
        state.save_history()?;
        return Ok(build_status(&state));
    }

    let changed = {
        let mut engine = state.engine.lock_ok();
        let history = engine.history_mut();
        match action.as_str() {
            "pin" => {
                let id = require_id(&id)?;
                let flag = flag.ok_or_else(|| "Missing pin flag.".to_string())?;
                history.set_pinned(&id, flag)
            }
            "favorite" | "favourite" => {
                let id = require_id(&id)?;
                let flag = flag.ok_or_else(|| "Missing favourite flag.".to_string())?;
                history.set_favorite(&id, flag)
            }
            "collection" => {
                let id = require_id(&id)?;
                let value = value.unwrap_or_default();
                let trimmed = value.trim();
                history.set_collection(
                    &id,
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    },
                )
            }
            "delete" => {
                let id = require_id(&id)?;
                history.remove(&id)
            }
            other => return Err(format!("Unknown history action '{other}'.")),
        }
    };
    if !changed {
        return Err("That history item no longer exists.".to_string());
    }
    state.save_history()?;
    Ok(build_status(&state))
}

#[tauri::command]
pub fn copy_history_item(state: State<'_, AppState>, id: String) -> Result<(), String> {
    copy_item_to_clipboard(&state, &id)
}

/// Copy arbitrary text (for example a pairing link) to the local clipboard
/// without adding it to history or syncing it to peers.
#[tauri::command]
pub fn copy_text(state: State<'_, AppState>, text: String) -> Result<(), String> {
    if text.is_empty() {
        return Err("There is nothing to copy.".into());
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err("That text is too large to copy.".into());
    }
    // Prime the engine so the watcher treats the change as already known.
    state.engine.lock_ok().prime_clipboard(Some(&text));
    crate::clipboard::write_text(&text).map_err(|e| format!("Could not copy to the clipboard: {e}"))
}

#[tauri::command]
pub fn forget_device(state: State<'_, AppState>, device_id: String) -> Result<StatusDto, String> {
    {
        let mut trust = state.trust.lock_ok();
        if !trust.remove(&device_id) {
            return Err("That device is not in your trusted list.".into());
        }
    }
    state.save_trust()?;
    // A forgotten device must not be re-dialled by auto-reconnect.
    let removed_addr = state.settings.lock_ok().known_addrs.remove(&device_id);
    if removed_addr.is_some() {
        state.save_settings()?;
    }
    net::close_peer_session(&state, &device_id);
    Ok(build_status(&state))
}

#[tauri::command]
pub fn update_permissions(
    state: State<'_, AppState>,
    device_id: String,
    clipboard_sync: bool,
    auto_apply: bool,
    receive_files: bool,
) -> Result<StatusDto, String> {
    {
        let mut trust = state.trust.lock_ok();
        let Some(device) = trust
            .devices
            .iter_mut()
            .find(|device| device.device_id == device_id)
        else {
            return Err("That device is not in your trusted list.".into());
        };
        device.permissions = DevicePermissions {
            clipboard_sync,
            auto_apply,
            receive_files,
        };
    }
    state.save_trust()?;
    Ok(build_status(&state))
}

#[tauri::command]
pub fn send_text(
    app: AppHandle,
    state: State<'_, AppState>,
    text: String,
) -> Result<usize, String> {
    if text.is_empty() {
        return Err("Type or paste some text to send.".into());
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err("That text is too large to send (the limit is 64 KiB).".into());
    }
    let item = {
        let mut engine = state.engine.lock_ok();
        engine
            .manual_item(&text, now_ms())
            .map_err(|e| format!("Could not prepare the item: {e}"))?
    };
    state.save_history()?;
    let queued = net::broadcast_item(&app, &item);
    let _ = app.emit("refresh", ());
    Ok(queued)
}

/// Offer a local file to one connected, trusted device over the encrypted
/// session. The session thread streams chunks and reports progress/results as
/// toasts. Only regular files up to 50 MiB are accepted.
#[tauri::command]
pub fn send_file(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: String,
    path: String,
) -> Result<(), String> {
    let path = PathBuf::from(path.trim());
    if path.as_os_str().is_empty() {
        return Err("Choose a file to send.".into());
    }
    {
        let registry = state.sessions.lock_ok();
        let Some(handle) = registry.sessions.get(&device_id) else {
            return Err("That device is not connected right now.".into());
        };
        if !handle.supports_files {
            return Err(
                "That device does not support file transfer (it may be running an older version)."
                    .into(),
            );
        }
    }
    let file = OutgoingFile::open(&path).map_err(|error| match error {
        pigeon_core::Error::TooLarge(size, _) => format!(
            "That file is {:.1} MiB; the limit is {} MiB.",
            size as f64 / (1024.0 * 1024.0),
            MAX_FILE_BYTES / (1024 * 1024)
        ),
        pigeon_core::Error::Protocol(_) => "Only regular files can be sent.".to_string(),
        pigeon_core::Error::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
            "That file no longer exists.".to_string()
        }
        other => format!("Could not read that file: {other}"),
    })?;

    let (tx, sending) = {
        let registry = state.sessions.lock_ok();
        let Some(handle) = registry.sessions.get(&device_id) else {
            return Err("That device is not connected right now.".into());
        };
        (handle.tx.clone(), handle.sending_file.clone())
    };
    if sending
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("A file is already being sent to that device. Wait for it to finish.".into());
    }
    if tx.send(SessionCmd::SendFile(file)).is_err() {
        sending.store(false, Ordering::SeqCst);
        return Err("The connection to that device closed.".into());
    }
    let _ = app.emit("refresh", ());
    Ok(())
}

/// Send an existing history item to every connected, trusted device with
/// clipboard sync enabled. Unlike `send_text` this does not add a new history
/// entry (the item is already there) and works for pinned favourites too.
/// Returns how many live sessions were queued (0 when nobody is connected).
#[tauri::command]
pub fn send_history_item(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<usize, String> {
    let item = {
        let engine = state.engine.lock_ok();
        engine.history().get(&id).map(|entry| entry.item.clone())
    };
    let Some(item) = item else {
        return Err("That history item no longer exists.".to_string());
    };
    let queued = net::broadcast_item(&app, &item);
    if queued > 0 {
        let _ = app.emit("refresh", ());
    }
    Ok(queued)
}

/// List the verified files sitting in the received folder (newest first,
/// temporary `.part` files and dotfiles excluded, capped at 50 entries).
#[tauri::command]
pub fn list_received_files(state: State<'_, AppState>) -> Result<Vec<ReceivedFileDto>, String> {
    Ok(list_received_in(&state.paths.received_dir()))
}

/// Read a directory of received files. Kept free of Tauri types so it can be
/// unit-tested with ordinary temporary folders.
pub fn list_received_in(dir: &std::path::Path) -> Vec<ReceivedFileDto> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<ReceivedFileDto> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.ends_with(".part") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let modified_at_ms = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        files.push(ReceivedFileDto {
            name,
            size: metadata.len(),
            modified_at_ms,
        });
    }
    files.sort_by(|a, b| {
        b.modified_at_ms
            .cmp(&a.modified_at_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
    files.truncate(50);
    files
}

/// Open the folder that receives verified incoming files in File Explorer.
#[tauri::command]
pub fn open_received_folder(state: State<'_, AppState>) -> Result<(), String> {
    let dir = state.paths.received_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create the received folder: {e}"))?;
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("Could not open the received folder: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err("Opening the received folder is only implemented on Windows.".into())
    }
}

#[tauri::command]
pub fn connect_trusted_device(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: String,
    addr: String,
) -> Result<(), String> {
    let parsed: SocketAddr = addr
        .trim()
        .parse()
        .map_err(|_| "Enter the address as IP:port, for example 192.168.1.25:47823.".to_string())?;
    {
        let trust = state.trust.lock_ok();
        if trust.find_by_id(&device_id).is_none() {
            return Err("Select a trusted device first.".into());
        }
    }
    net::connect_trusted_async(app, device_id, parsed);
    Ok(())
}

fn require_id(id: &Option<String>) -> Result<String, String> {
    id.clone()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Missing history item id.".to_string())
}

fn copy_item_to_clipboard(state: &AppState, id: &str) -> Result<(), String> {
    let item = {
        let engine = state.engine.lock_ok();
        engine.history().get(id).map(|entry| entry.item.clone())
    };
    let Some(item) = item else {
        return Err("That history item no longer exists.".to_string());
    };
    // Mark the hash before writing so the watcher does not record the copy as
    // a brand-new local item or echo it to peers.
    state.engine.lock_ok().note_applied_to_clipboard(&item);
    crate::clipboard::write_text(&item.text)
        .map_err(|e| format!("Could not copy to the clipboard: {e}"))
}

fn make_qr_svg(uri: &str) -> Result<String, String> {
    use qrcode::render::svg;
    use qrcode::{EcLevel, QrCode};

    let code = QrCode::with_error_correction_level(uri.as_bytes(), EcLevel::M)
        .map_err(|e| format!("Could not build the QR code: {e}"))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(236, 236)
        .quiet_zone(true)
        .dark_color(svg::Color("#0f172a"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

#[cfg(test)]
mod tests {
    use super::{list_received_in, validate_web_port};

    #[test]
    fn web_port_accepts_disabled_and_unprivileged_ports_only() {
        assert_eq!(validate_web_port(0), Ok(0));
        assert_eq!(validate_web_port(1024), Ok(1024));
        assert_eq!(validate_web_port(47825), Ok(47825));
        assert_eq!(validate_web_port(65535), Ok(65535));
        for rejected in [1, 80, 443, 1023] {
            assert!(
                validate_web_port(rejected).is_err(),
                "{rejected} should be rejected"
            );
        }
    }

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pastepigeon-test-{tag}-{}-{}",
            std::process::id(),
            pigeon_core::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn list_received_skips_partials_and_dotfiles_and_sorts_newest_first() {
        let dir = scratch_dir("received");
        std::fs::write(dir.join("older.txt"), b"one").unwrap();
        std::fs::write(dir.join("newer.bin"), b"12345").unwrap();
        std::fs::write(dir.join(".pastepigeon-abc.part"), b"partial").unwrap();
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        std::fs::write(dir.join("leftover.part"), b"x").unwrap();
        std::fs::create_dir(dir.join("subdir")).unwrap();

        // Make sure the ordering is deterministic even on coarse filesystems.
        let base =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(dir.join("older.txt"))
            .unwrap()
            .set_modified(base)
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(dir.join("newer.bin"))
            .unwrap()
            .set_modified(base + std::time::Duration::from_secs(60))
            .unwrap();

        let files = list_received_in(&dir);
        let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["newer.bin", "older.txt"]);
        assert_eq!(files[0].size, 5);
        assert_eq!(files[1].size, 3);
        assert!(files[0].modified_at_ms > files[1].modified_at_ms);

        let _ = std::fs::remove_dir_all(&dir);
        assert!(list_received_in(&dir).is_empty());
    }
}
