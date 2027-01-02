//! `pigeon` — headless PastePigeon node.
//!
//! A real, end-to-end encrypted node that can host a pairing window or join one
//! over TCP, using the same `pigeon-core` protocol as the Windows app. It keeps
//! identity, trust and history under a data directory and "applies" received
//! clipboard text to `<data-dir>/clipboard.txt` (headless stand-in for the OS
//! clipboard).

use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use pigeon_core::connection::{parse_platform, ActiveSession};
use pigeon_core::discovery::{
    DiscoveredPeer, DiscoveryBrowser, DiscoveryResponder, DEFAULT_DISCOVERY_PORT,
};
use pigeon_core::history::{History, HistoryFilter, SourceFilter};
use pigeon_core::identity::{Identity, Platform};
use pigeon_core::model::ContentKind;
use pigeon_core::protocol::AckStatus;
use pigeon_core::{
    accept_connection, connect_to_host, connect_trusted_host, normalize_host_port, now_ms,
    AuthPrompt, ClipboardItem, FileOffer, FileReceiver, OutgoingFile, PairingOffer, PairingUri,
    RemoteOutcome, Result, Session, SyncEngine, SyncPolicy, TrustStore, TrustedDevice, WireMessage,
    PROTOCOL_VERSION,
};

const DEFAULT_BIND: &str = "0.0.0.0:47823";
const DEFAULT_PAIR_TTL_SECS: u64 = 300;

fn main() -> ExitCode {
    let raw: Vec<String> = env::args().skip(1).collect();
    match run(raw) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(raw: Vec<String>) -> std::result::Result<(), String> {
    // Pull out global options first.
    let mut data_dir_override: Option<PathBuf> = None;
    let mut args: Vec<String> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == "--data-dir" {
            let value = raw
                .get(i + 1)
                .ok_or_else(|| "--data-dir requires a path".to_string())?;
            data_dir_override = Some(PathBuf::from(value));
            i += 2;
        } else if let Some(value) = raw[i].strip_prefix("--data-dir=") {
            data_dir_override = Some(PathBuf::from(value));
            i += 1;
        } else {
            args.push(raw[i].clone());
            i += 1;
        }
    }

    let Some(command) = args.first().cloned() else {
        print_help();
        return Ok(());
    };
    let rest = &args[1..];
    if command == "--help" || command == "-h" || command == "help" {
        print_help();
        return Ok(());
    }
    if command == "--version" || command == "-V" {
        println!("pigeon {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let data_dir = data_dir_override.unwrap_or_else(default_data_dir);
    fs::create_dir_all(&data_dir).map_err(|e| format!("cannot create data dir: {e}"))?;

    match command.as_str() {
        "info" => cmd_info(&data_dir),
        "devices" => cmd_devices(&data_dir),
        "forget" => cmd_forget(&data_dir, rest),
        "history" => cmd_history(&data_dir, rest),
        "host" => cmd_host(&data_dir, rest),
        "join" => cmd_join(&data_dir, rest),
        "send" => cmd_send(&data_dir, rest),
        "send-file" => cmd_send_file(&data_dir, rest),
        "discover" => cmd_discover(&data_dir, rest),
        other => Err(format!("unknown command '{other}'. Run `pigeon --help`.")),
    }
}

fn print_help() {
    println!(
        "\
pigeon {} — headless PastePigeon node

USAGE:
    pigeon [--data-dir <path>] <command> [options]

COMMANDS:
    info        Show this device's id, name, platform and storage location
    devices     List trusted (paired) devices
    forget <id> Remove a trusted device (accepts a unique id prefix)
    history     Browse local clipboard history
    host        Listen for pairing/trusted connections and receive clipboard items
    join        Pair with a host using a pastepigeon:// URI
    send        Send clipboard text to an already-trusted host
    send-file   Send a file (up to 50 MiB) to an already-trusted host
    discover    List trusted devices that answer on the local network
    help        Show this help

Run `pigeon <command> --help` for command-specific options.
",
        env!("CARGO_PKG_VERSION")
    );
}

fn default_data_dir() -> PathBuf {
    if let Ok(dir) = env::var("PIGEON_DATA_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    #[cfg(windows)]
    {
        if let Ok(appdata) = env::var("APPDATA") {
            if !appdata.trim().is_empty() {
                return PathBuf::from(appdata).join("PastePigeon");
            }
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".local/share/pastepigeon");
        }
    }
    PathBuf::from(".pigeon")
}

fn default_device_name() -> String {
    for key in ["PIGEON_DEVICE_NAME", "COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = env::var(key) {
            if !value.trim().is_empty() {
                return value;
            }
        }
    }
    "PastePigeon node".to_string()
}

/// Tiny argument parser: `--flag`, `--key value`, and positionals.
struct Args {
    values: HashMap<String, String>,
    switches: Vec<String>,
    positionals: Vec<String>,
}

impl Args {
    fn parse(raw: &[String], value_flags: &[&str]) -> std::result::Result<Self, String> {
        let mut values = HashMap::new();
        let mut switches = Vec::new();
        let mut positionals = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            let arg = &raw[i];
            if let Some(name) = arg.strip_prefix("--") {
                let (name, inline) = match name.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_string())),
                    None => (name, None),
                };
                if value_flags.contains(&name) {
                    let value = match inline {
                        Some(v) => v,
                        None => {
                            let v = raw
                                .get(i + 1)
                                .ok_or_else(|| format!("--{name} requires a value"))?
                                .clone();
                            i += 1;
                            v
                        }
                    };
                    values.insert(name.to_string(), value);
                } else if inline.is_some() {
                    return Err(format!("--{name} does not take a value"));
                } else {
                    switches.push(name.to_string());
                }
            } else {
                positionals.push(arg.clone());
            }
            i += 1;
        }
        Ok(Self {
            values,
            switches,
            positionals,
        })
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn has(&self, name: &str) -> bool {
        self.switches.iter().any(|s| s == name)
    }
}

struct State {
    dir: PathBuf,
    identity: Identity,
    trust: TrustStore,
    engine: SyncEngine,
}

impl State {
    fn load(dir: &Path) -> std::result::Result<Self, String> {
        let identity = Identity::load_or_create(
            &dir.join("identity.json"),
            &default_device_name(),
            Platform::current(),
        )
        .map_err(|e| format!("identity: {e}"))?;
        let trust = TrustStore::load_or_default(&dir.join("trust.json"))
            .map_err(|e| format!("trust store: {e}"))?;
        let policy = SyncPolicy::default();
        let history =
            History::load_or_default(&dir.join("history.json"), policy.max_history_entries)
                .map_err(|e| format!("history: {e}"))?;
        let engine = SyncEngine::from_identity(&identity, history, policy);
        Ok(Self {
            dir: dir.to_path_buf(),
            identity,
            trust,
            engine,
        })
    }

    fn save_trust(&self) -> std::result::Result<(), String> {
        self.trust
            .save(&self.dir.join("trust.json"))
            .map_err(|e| format!("saving trust store: {e}"))
    }

    fn save_history(&self) -> std::result::Result<(), String> {
        self.engine
            .history()
            .save(&self.dir.join("history.json"))
            .map_err(|e| format!("saving history: {e}"))
    }

    fn save_identity(&self) -> std::result::Result<(), String> {
        self.identity
            .save(&self.dir.join("identity.json"))
            .map_err(|e| format!("saving identity: {e}"))
    }
}

fn cmd_info(dir: &Path) -> std::result::Result<(), String> {
    let state = State::load(dir)?;
    println!("device_id:   {}", state.identity.device_id());
    println!("name:        {}", state.identity.name);
    println!("platform:    {}", state.identity.platform.as_str());
    println!("data_dir:    {}", state.dir.display());
    println!("trusted:     {}", state.trust.devices.len());
    println!("history:     {}", state.engine.history().len());
    println!("protocol:    {PROTOCOL_VERSION}");
    Ok(())
}

fn cmd_devices(dir: &Path) -> std::result::Result<(), String> {
    let state = State::load(dir)?;
    if state.trust.devices.is_empty() {
        println!("No trusted devices. Run `pigeon host --pair` and `pigeon join <uri>`.");
        return Ok(());
    }
    for device in &state.trust.devices {
        println!(
            "{}  {:<10} {:<24} clipboard_sync={} auto_apply={} receive_files={}",
            device.device_id,
            device.platform.as_str(),
            device.name,
            device.permissions.clipboard_sync,
            device.permissions.auto_apply,
            device.permissions.receive_files
        );
    }
    Ok(())
}

fn cmd_forget(dir: &Path, raw: &[String]) -> std::result::Result<(), String> {
    let args = Args::parse(raw, &[])?;
    let Some(prefix) = args.positionals.first() else {
        return Err("usage: pigeon forget <device-id>".into());
    };
    let mut state = State::load(dir)?;
    let matches: Vec<String> = state
        .trust
        .devices
        .iter()
        .filter(|d| d.device_id.starts_with(prefix))
        .map(|d| d.device_id.clone())
        .collect();
    match matches.as_slice() {
        [] => Err(format!("no trusted device matches '{prefix}'")),
        [id] => {
            let id = id.clone();
            state.trust.remove(&id);
            state.save_trust()?;
            println!("Forgot device {id}.");
            Ok(())
        }
        _ => Err(format!(
            "'{prefix}' matches more than one device; be more specific"
        )),
    }
}

fn cmd_history(dir: &Path, raw: &[String]) -> std::result::Result<(), String> {
    let args = Args::parse(raw, &["query", "kind", "limit", "source"])?;
    let state = State::load(dir)?;
    let kind = match args.value("kind") {
        Some("text") => Some(ContentKind::Text),
        Some("link") => Some(ContentKind::Link),
        Some("code") => Some(ContentKind::Code),
        Some(other) => return Err(format!("unknown kind '{other}' (text|link|code)")),
        None => None,
    };
    let source = match args.value("source") {
        Some("local") => SourceFilter::Local,
        Some("remote") => SourceFilter::Remote,
        Some("pinned") => SourceFilter::Pinned,
        Some("favorites") | Some("favourites") => SourceFilter::Favorites,
        Some("all") | None => SourceFilter::All,
        Some(other) => return Err(format!("unknown source '{other}'")),
    };
    let limit = match args.value("limit") {
        Some(v) => Some(
            v.parse::<usize>()
                .map_err(|_| "limit must be a number".to_string())?,
        ),
        None => None,
    };
    let entries = state.engine.history().search(&HistoryFilter {
        query: args.value("query").map(str::to_string),
        kind,
        source,
        collection: None,
        limit,
    });
    if entries.is_empty() {
        println!("History is empty for this filter.");
        return Ok(());
    }
    for entry in entries {
        let source = match &entry.source {
            pigeon_core::EntrySource::Local => "local".to_string(),
            pigeon_core::EntrySource::Remote { device_name, .. } => format!("from {device_name}"),
        };
        let flags = format!(
            "{}{}",
            if entry.pinned { " *" } else { "" },
            if entry.favorite { " <3" } else { "" }
        );
        println!(
            "{}  {:<4} {:<18} {}{}  {}",
            entry.item.id,
            format!("{:?}", entry.item.kind).to_lowercase(),
            source,
            entry.preview(72),
            flags,
            entry
                .collection
                .as_deref()
                .map(|c| format!(" [{}]", c))
                .unwrap_or_default()
        );
    }
    Ok(())
}

/// Pick the address to advertise in pairing links.
fn advertised_addr(bind: SocketAddr, listener_addr: SocketAddr) -> SocketAddr {
    if bind.ip().is_unspecified() {
        if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
            if socket.connect("8.8.8.8:80").is_ok() {
                if let Ok(local) = socket.local_addr() {
                    if !local.ip().is_unspecified() && !local.ip().is_loopback() {
                        return SocketAddr::new(local.ip(), listener_addr.port());
                    }
                }
            }
        }
        SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), listener_addr.port())
    } else {
        listener_addr
    }
}

fn approve_sas(prompt: &AuthPrompt, auto_yes: bool) -> bool {
    println!();
    if prompt.pairing {
        println!("New device wants to pair:");
    } else {
        println!("Device authentication:");
    }
    println!(
        "  Device:  {} ({})",
        prompt.peer_name,
        prompt.peer_platform.as_str()
    );
    println!("  ID:      {}", prompt.peer_device_id);
    println!("  Code:    {}", prompt.sas);
    if auto_yes {
        println!("  Auto-approved (--yes).");
        return true;
    }
    print!("  Does the other device show the same 6-digit code? [y/N] ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    match io::stdin().lock().read_line(&mut line) {
        Ok(_) => matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
        Err(_) => false,
    }
}

fn single_line(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_whitespace() || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .take(max_chars)
        .collect();
    let suffix = if text.chars().count() > max_chars {
        "…"
    } else {
        ""
    };
    format!("{}{}", cleaned.trim(), suffix)
}

fn apply_clipboard(dir: &Path, text: &str) {
    let path = dir.join("clipboard.txt");
    if let Err(e) = fs::write(&path, text) {
        eprintln!("warning: could not write clipboard.txt: {e}");
    }
}

fn handle_wire_message(
    message: WireMessage,
    session: &mut Session,
    state: &mut State,
    receiver: &mut FileReceiver,
    peer: &TrustedDevice,
    wait_ack_for: Option<&str>,
) -> Result<bool> {
    match message {
        WireMessage::ClipboardUpdate { item } => {
            let outcome = if !peer.permissions.clipboard_sync {
                RemoteOutcome::Rejected {
                    reason: "clipboard sync is disabled for this device".into(),
                }
            } else {
                state
                    .engine
                    .receive_remote(item.clone(), &session.remote_device_id(), now_ms())
            };
            let (status, reason, applied) = match &outcome {
                RemoteOutcome::Stored { item } => {
                    if peer.permissions.auto_apply {
                        state.engine.note_applied_to_clipboard(item);
                        (AckStatus::Stored, None, Some(item.text.clone()))
                    } else {
                        (AckStatus::Stored, None, None)
                    }
                }
                RemoteOutcome::Duplicate => (AckStatus::Duplicate, None, None),
                RemoteOutcome::BlockedSensitive { reasons } => {
                    (AckStatus::BlockedSensitive, Some(reasons.join(",")), None)
                }
                RemoteOutcome::Rejected { reason } => {
                    (AckStatus::Rejected, Some(reason.clone()), None)
                }
            };
            match &outcome {
                RemoteOutcome::Stored { item } => {
                    if let Some(text) = applied {
                        apply_clipboard(&state.dir, &text);
                        println!(
                            "[clipboard] {}  (from {} / {})",
                            single_line(&text, 120),
                            peer.name,
                            item.id
                        );
                    } else {
                        println!(
                            "[history] stored {} bytes from {} (auto-apply is off for this device)",
                            item.text.len(),
                            peer.name
                        );
                    }
                }
                RemoteOutcome::Duplicate => {
                    println!("[duplicate] item {} already known", item.id);
                }
                RemoteOutcome::BlockedSensitive { reasons } => {
                    println!(
                        "[blocked] sensitive clipboard content from {} stayed off this device ({})",
                        peer.name,
                        reasons.join(", ")
                    );
                }
                RemoteOutcome::Rejected { reason } => {
                    println!("[rejected] item from {}: {}", peer.name, reason);
                }
            }
            let _ = io::stdout().flush();
            session.send(&WireMessage::ClipboardAck {
                item_id: item.id,
                status,
                reason,
            })?;
            Ok(false)
        }
        WireMessage::ClipboardAck {
            item_id,
            status,
            reason,
        } => {
            println!(
                "ACK item={} status={} {}",
                item_id,
                ack_label(status),
                reason.unwrap_or_default()
            );
            let _ = io::stdout().flush();
            Ok(wait_ack_for == Some(item_id.as_str()))
        }
        WireMessage::FileOffer {
            transfer_id,
            name,
            size,
            blake3,
        } => {
            let offer = FileOffer {
                transfer_id: transfer_id.clone(),
                name,
                size,
                blake3,
            };
            let reply = receiver.handle_offer(&offer, peer.permissions.receive_files);
            match &reply {
                WireMessage::FileResponse { accepted: true, .. } => {
                    println!(
                        "[file] receiving {:?} ({} bytes) from {} (id={})",
                        offer.name, offer.size, peer.name, transfer_id
                    );
                }
                WireMessage::FileResponse {
                    accepted: false,
                    reason,
                    ..
                } => {
                    println!(
                        "FILE_REJECTED id={} reason={}",
                        transfer_id,
                        reason.clone().unwrap_or_default()
                    );
                }
                _ => {}
            }
            let _ = io::stdout().flush();
            session.send(&reply)?;
            Ok(false)
        }
        WireMessage::FileChunk {
            transfer_id,
            index,
            data,
        } => {
            if let Some(abort) = receiver.handle_chunk(&transfer_id, index, &data) {
                if let WireMessage::FileResult { reason, .. } = &abort {
                    println!(
                        "FILE_FAILED id={} reason={}",
                        transfer_id,
                        reason.clone().unwrap_or_default()
                    );
                    let _ = io::stdout().flush();
                }
                session.send(&abort)?;
            }
            Ok(false)
        }
        WireMessage::FileComplete { transfer_id } => {
            let (result, saved) = receiver.handle_complete(&transfer_id);
            if let Some(path) = saved {
                println!(
                    "FILE_SAVED id={} name={:?} bytes={} path={:?}",
                    transfer_id,
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    path.metadata().map(|m| m.len()).unwrap_or(0),
                    path.display().to_string()
                );
            } else if let WireMessage::FileResult { reason, .. } = &result {
                println!(
                    "FILE_FAILED id={} reason={}",
                    transfer_id,
                    reason.clone().unwrap_or_default()
                );
            }
            let _ = io::stdout().flush();
            session.send(&result)?;
            Ok(false)
        }
        WireMessage::FileResponse { .. } | WireMessage::FileResult { .. } => {
            println!("[ignored] unexpected file control message after session admission");
            Ok(false)
        }
        WireMessage::Ping { nonce } => {
            session.send(&WireMessage::Pong { nonce })?;
            Ok(false)
        }
        WireMessage::Pong { .. } => Ok(false),
        WireMessage::Goodbye { reason } => {
            println!("PEER_GOODBYE {}", reason.unwrap_or_default());
            let _ = io::stdout().flush();
            Ok(true)
        }
        other => {
            let name = match other {
                WireMessage::Hello { .. } => "hello",
                WireMessage::HelloAck { .. } => "hello_ack",
                WireMessage::SasConfirm { .. } => "sas_confirm",
                _ => "message",
            };
            println!("[ignored] unexpected {name} after session admission");
            Ok(false)
        }
    }
}

fn ack_label(status: AckStatus) -> &'static str {
    match status {
        AckStatus::Stored => "stored",
        AckStatus::Duplicate => "duplicate",
        AckStatus::BlockedSensitive => "blocked_sensitive",
        AckStatus::Rejected => "rejected",
    }
}

fn send_item(session: &mut Session, state: &mut State, text: &str) -> Result<Option<String>> {
    let item: ClipboardItem = state.engine.manual_item(text, now_ms())?;
    session.send(&WireMessage::ClipboardUpdate { item: item.clone() })?;
    println!(
        "SENT id={} bytes={} kind={:?}",
        item.id,
        item.text.len(),
        item.kind
    );
    let _ = io::stdout().flush();
    Ok(Some(item.id))
}

fn announce_session(active: &ActiveSession) {
    println!(
        "SESSION_ESTABLISHED peer={} name=\"{}\" platform={} newly_paired={} sas={}",
        active.peer.device_id,
        active.peer.name,
        active.peer.platform.as_str(),
        active.newly_paired,
        active.sas
    );
    let _ = io::stdout().flush();
}

fn serve(
    active: &mut ActiveSession,
    state: &mut State,
    receiver: &mut FileReceiver,
    wait_ack_for: Option<String>,
) -> Result<()> {
    var_loop(active, state, receiver, wait_ack_for)
}

fn var_loop(
    active: &mut ActiveSession,
    state: &mut State,
    receiver: &mut FileReceiver,
    wait_ack_for: Option<String>,
) -> Result<()> {
    loop {
        let message: WireMessage = match active.session.recv() {
            Ok(m) => m,
            Err(pigeon_core::Error::Disconnected) => {
                println!("PEER_DISCONNECTED");
                let _ = io::stdout().flush();
                break;
            }
            Err(e) => {
                println!("SESSION_ERROR {e}");
                let _ = io::stdout().flush();
                break;
            }
        };
        let done = handle_wire_message(
            message,
            &mut active.session,
            state,
            receiver,
            &active.peer,
            wait_ack_for.as_deref(),
        )?;
        if done {
            break;
        }
    }
    Ok(())
}

fn parse_discovery_port(args: &Args) -> std::result::Result<u16, String> {
    match args.value("discovery-port") {
        Some(value) => value
            .parse::<u16>()
            .map_err(|_| "discovery-port must be a UDP port number (1-65535)".to_string()),
        None => Ok(DEFAULT_DISCOVERY_PORT),
    }
}

fn parse_timeout_secs(args: &Args, default_secs: f64) -> std::result::Result<f64, String> {
    let secs = match args.value("timeout") {
        Some(value) => value
            .parse::<f64>()
            .map_err(|_| "timeout must be a number of seconds".to_string())?,
        None => default_secs,
    };
    if !(secs > 0.0 && secs <= 60.0) {
        return Err("timeout must be greater than 0 and at most 60 seconds".into());
    }
    Ok(secs)
}

fn cmd_discover(dir: &Path, raw: &[String]) -> std::result::Result<(), String> {
    let args = Args::parse(raw, &["timeout", "discovery-port"])?;
    if args.has("help") {
        println!(
            "\
USAGE: pigeon discover [options]

Broadcast a discovery probe and print trusted devices that answer on the
local network. The probe contains no device ids or clipboard data; responders
announce their device id, display name and TCP listen port.

  --timeout <seconds>      How long to wait for answers (default 2)
  --discovery-port <port>  UDP discovery port (default {DEFAULT_DISCOVERY_PORT})
"
        );
        return Ok(());
    }
    let port = parse_discovery_port(&args)?;
    if port == 0 {
        return Err("discovery-port must be between 1 and 65535".into());
    }
    let timeout = Duration::from_secs_f64(parse_timeout_secs(&args, 2.0)?);
    let state = State::load(dir)?;
    let self_id = state.identity.device_id();
    let browser =
        DiscoveryBrowser::bind(port).map_err(|e| format!("cannot open discovery socket: {e}"))?;

    let deadline = Instant::now() + timeout;
    let mut next_probe = Instant::now();
    let mut found: BTreeMap<String, DiscoveredPeer> = BTreeMap::new();
    while Instant::now() < deadline {
        if Instant::now() >= next_probe {
            let _ = browser.probe();
            next_probe = Instant::now() + Duration::from_millis(600);
        }
        for peer in browser.drain_trusted(&self_id, &state.trust) {
            found.entry(peer.device_id.clone()).or_insert(peer);
        }
        thread::sleep(Duration::from_millis(40));
    }
    for peer in found.values() {
        println!(
            "FOUND device_id={} name={:?} addr={}",
            peer.device_id, peer.name, peer.addr
        );
    }
    println!("DISCOVERED_COUNT={}", found.len());
    Ok(())
}

fn cmd_host(dir: &Path, raw: &[String]) -> std::result::Result<(), String> {
    let args = Args::parse(
        raw,
        &[
            "bind",
            "name",
            "ttl",
            "send",
            "send-file",
            "sensitive",
            "max-sessions",
            "discovery-port",
            "save-dir",
            "advertise",
        ],
    )?;
    if args.has("help") {
        println!(
            "\
USAGE: pigeon host [options]

  --bind <addr>         Listen address (default {DEFAULT_BIND})
  --name <name>         Override this device's display name
  --pair                Open a one-time pairing window and print a pastepigeon:// URI
  --advertise <host:port>
                        Address to put in the pairing link when it differs from the
                        LAN IP: a VPN/Tailscale IP or a DDNS hostname (requires --pair)
  --ttl <seconds>       Pairing window lifetime (default {DEFAULT_PAIR_TTL_SECS})
  --yes                 Approve pairing codes automatically (testing / demos only)
  --send <text>         Send this text to the connected device right after admission
  --send-file <path>    Send this file to the connected device right after admission
  --once                Exit after the first completed session
  --sensitive <mode>    block (default) or allow automatic sensitive-content sync
  --max-sessions <n>    Exit after n sessions
  --discover            Answer LAN discovery probes for this host
  --discovery-port <p>  UDP port for --discover (default {DEFAULT_DISCOVERY_PORT})
  --save-dir <dir>      Folder for received files (default <data-dir>/received)
"
        );
        return Ok(());
    }
    let bind: SocketAddr = args
        .value("bind")
        .unwrap_or(DEFAULT_BIND)
        .parse()
        .map_err(|_| "bind must be an IP:port address".to_string())?;
    let ttl_secs: u64 = args
        .value("ttl")
        .map(|v| {
            v.parse()
                .map_err(|_| "ttl must be a positive number".to_string())
        })
        .transpose()?
        .unwrap_or(DEFAULT_PAIR_TTL_SECS);
    let once = args.has("once");
    let auto_yes = args.has("yes");
    let max_sessions: Option<u32> = args
        .value("max-sessions")
        .map(|v| {
            v.parse()
                .map_err(|_| "max-sessions must be a number".to_string())
        })
        .transpose()?;

    let mut state = State::load(dir)?;
    if let Some(name) = args.value("name") {
        state.identity.set_profile(name, state.identity.platform);
        state.save_identity()?;
    }
    let save_dir = args
        .value("save-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| state.dir.join("received"));
    let mut receiver = FileReceiver::new(save_dir);
    if let Some(mode) = args.value("sensitive") {
        let policy = match mode {
            "block" => pigeon_core::SensitivePolicy::Block,
            "allow" => pigeon_core::SensitivePolicy::Allow,
            other => return Err(format!("unknown sensitive mode '{other}' (block|allow)")),
        };
        state.engine.set_sensitive_policy(policy);
    }

    let listener = TcpListener::bind(bind).map_err(|e| format!("cannot bind {bind}: {e}"))?;
    let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let advertise = advertised_addr(bind, local_addr);

    // Kept alive for the lifetime of the host loop; dropping it stops the
    // responder thread. Discovery is opt-in so headless nodes stay silent on
    // the LAN unless asked.
    let _discovery_responder = if args.has("discover") {
        let discovery_port = parse_discovery_port(&args)?;
        if discovery_port == 0 {
            return Err("discovery-port must be between 1 and 65535".into());
        }
        match DiscoveryResponder::spawn(
            state.identity.device_id(),
            state.identity.name.clone(),
            local_addr.port(),
            discovery_port,
        ) {
            Ok(responder) => {
                println!(
                    "DISCOVERY port={discovery_port} device_id={}",
                    state.identity.device_id()
                );
                Some(responder)
            }
            Err(e) => {
                eprintln!("warning: LAN discovery unavailable on UDP port {discovery_port}: {e}");
                None
            }
        }
    } else {
        None
    };

    let advertise_override = args.value("advertise");
    if advertise_override.is_some() && !args.has("pair") {
        return Err("--advertise requires --pair".into());
    }
    let mut offer = if args.has("pair") {
        let offer = match advertise_override {
            Some(host) => PairingOffer::with_host(&state.identity, host, ttl_secs * 1000, now_ms())
                .map_err(|e| format!("invalid --advertise address: {e}"))?,
            None => PairingOffer::new(&state.identity, advertise, ttl_secs * 1000, now_ms())
                .map_err(|e| e.to_string())?,
        };
        let uri = offer.uri().map_err(|e| e.to_string())?.to_uri();
        println!("PAIRING_URI={uri}");
        Some(offer)
    } else {
        None
    };
    println!(
        "LISTENING addr={local_addr} device_id={}",
        state.identity.device_id()
    );
    if offer.is_none() {
        println!("Pairing is closed; only already-trusted devices can connect.");
    }
    let _ = io::stdout().flush();

    let mut sessions: u32 = 0;
    'accept: loop {
        let (stream, peer_addr) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) => {
                eprintln!("accept failed: {e}");
                continue;
            }
        };
        println!("INCOMING from {peer_addr}");
        let _ = io::stdout().flush();

        let admission = {
            let prompt = |p: &AuthPrompt| approve_sas(p, auto_yes);
            accept_connection(
                stream,
                &state.identity,
                &mut state.trust,
                offer.as_mut(),
                now_ms(),
                &mut { prompt },
            )
        };

        let mut active = match admission {
            Ok(active) => active,
            Err(e) => {
                println!("REFUSED {e}");
                let _ = io::stdout().flush();
                continue;
            }
        };
        state.save_trust()?;
        announce_session(&active);

        // The file goes first so the follow-up text (and its ack) can be
        // consumed by the serve loop below.
        if let Some(file_path) = args.value("send-file").map(PathBuf::from) {
            let mut outgoing =
                OutgoingFile::open(&file_path).map_err(|e| format!("cannot send file: {e}"))?;
            let offer = outgoing.offer().clone();
            if !active.supports_file_transfer() {
                println!(
                    "FILE_SKIPPED id={} reason=peer_without_file_transfer",
                    offer.transfer_id
                );
                let _ = io::stdout().flush();
            } else if let Err(e) = transfer_file(&mut active.session, &offer, &mut outgoing) {
                println!("FILE_ERROR {e}");
                let _ = io::stdout().flush();
            }
        }

        let sent_id = match args.value("send") {
            Some(text) => {
                send_item(&mut active.session, &mut state, text).map_err(|e| e.to_string())?
            }
            None => None,
        };

        // Bound idle sessions so a vanished peer cannot hang forever unless a
        // pairing link may still be used later. 0 disables the idle timeout.
        let _ = active
            .session
            .set_read_timeout(Some(Duration::from_secs(60 * 30)));
        if let Err(e) = serve(&mut active, &mut state, &mut receiver, sent_id.clone()) {
            println!("SESSION_ERROR {e}");
        }
        receiver.cancel_active();
        let _ = active.session.send(&WireMessage::Goodbye {
            reason: Some("host closing".into()),
        });
        active.session.shutdown();
        state.save_history()?;
        state.save_trust()?;
        sessions += 1;
        println!("SESSION_CLOSED");
        println!("HISTORY_COUNT={}", state.engine.history().len());
        let _ = io::stdout().flush();

        if once || max_sessions.map(|m| sessions >= m).unwrap_or(false) {
            break 'accept;
        }
        // A consumed pairing offer is never reissued automatically.
        if offer.as_ref().map(|o| o.used).unwrap_or(false) {
            offer = None;
        }
    }
    Ok(())
}

fn cmd_join(dir: &Path, raw: &[String]) -> std::result::Result<(), String> {
    let args = Args::parse(raw, &["name", "send"])?;
    if args.has("help") {
        println!(
            "\
USAGE: pigeon join <pastepigeon://pair?...> [options]

  --name <name>   Override this device's display name
  --yes           Approve the pairing code automatically (testing / demos only)
  --send <text>   Send this text to the host right after admission
"
        );
        return Ok(());
    }
    let Some(uri_text) = args.positionals.first() else {
        return Err("usage: pigeon join <pastepigeon://pair?...>".into());
    };
    let uri = PairingUri::parse(uri_text).map_err(|e| e.to_string())?;
    let auto_yes = args.has("yes");
    let mut state = State::load(dir)?;
    if let Some(name) = args.value("name") {
        state.identity.set_profile(name, state.identity.platform);
        state.save_identity()?;
    }

    println!("Connecting to {} ({}) ...", uri.name, uri.host);
    let mut active = {
        let mut prompt = |p: &AuthPrompt| approve_sas(p, auto_yes);
        connect_to_host(
            &uri,
            &state.identity,
            &mut state.trust,
            now_ms(),
            &mut prompt,
        )
        .map_err(|e| format!("pairing failed: {e}"))?
    };
    state.save_trust()?;
    announce_session(&active);

    let sent_id = match args.value("send") {
        Some(text) => {
            send_item(&mut active.session, &mut state, text).map_err(|e| e.to_string())?
        }
        None => None,
    };

    let mut receiver = FileReceiver::new(state.dir.join("received"));
    serve(&mut active, &mut state, &mut receiver, sent_id).map_err(|e| e.to_string())?;
    receiver.cancel_active();
    let _ = active.session.send(&WireMessage::Goodbye {
        reason: Some("client closing".into()),
    });
    active.session.shutdown();
    state.save_history()?;
    state.save_trust()?;
    println!("HISTORY_COUNT={}", state.engine.history().len());
    Ok(())
}

/// Probe for a specific trusted device and return the first answer, or an
/// error if none arrives before `timeout`.
fn discover_peer(
    trust: &TrustStore,
    self_id: &str,
    device_id: &str,
    port: u16,
    timeout: Duration,
) -> std::result::Result<DiscoveredPeer, String> {
    let browser =
        DiscoveryBrowser::bind(port).map_err(|e| format!("cannot open discovery socket: {e}"))?;
    let deadline = Instant::now() + timeout;
    let mut next_probe = Instant::now();
    while Instant::now() < deadline {
        if Instant::now() >= next_probe {
            let _ = browser.probe();
            next_probe = Instant::now() + Duration::from_millis(600);
        }
        if let Some(peer) = browser
            .drain_trusted(self_id, trust)
            .into_iter()
            .find(|peer| peer.device_id == device_id)
        {
            return Ok(peer);
        }
        thread::sleep(Duration::from_millis(40));
    }
    Err(format!(
        "no announcement received for trusted device {} on UDP port {port} (is the host running with --discover?)",
        &device_id[..device_id.len().min(8)]
    ))
}

/// Resolve the target host address and device id from an explicit
/// `host:port` positional (IP literal or DNS hostname) or from a LAN
/// discovery probe (`--discover`).
fn resolve_send_target(
    args: &Args,
    state: &State,
) -> std::result::Result<(String, String), String> {
    let discover = args.has("discover");
    match (args.positionals.first(), discover) {
        (Some(_), true) => Err("give either a host address or --discover, not both".into()),
        (None, false) => {
            Err("usage: <host-address> --device <id> (or --discover --device <id>)".into())
        }
        (Some(addr_text), false) => {
            let addr = normalize_host_port(addr_text).map_err(|e| {
                format!(
                    "host address must be hostname:port or IP:port (for example 192.168.1.20:47823 or my-pc.tailnet.ts.net:47823): {e}"
                )
            })?;
            let Some(prefix) = args.value("device") else {
                return Err(
                    "specify --device <host-device-id> (run `pigeon devices` on the host)".into(),
                );
            };
            Ok((addr, resolve_device(&state.trust, prefix)?))
        }
        (None, true) => {
            let Some(prefix) = args.value("device") else {
                return Err("--device is required with --discover".into());
            };
            let host_id = resolve_device(&state.trust, prefix)?;
            let port = parse_discovery_port(args)?;
            if port == 0 {
                return Err("discovery-port must be between 1 and 65535".into());
            }
            let timeout = Duration::from_secs_f64(parse_timeout_secs(args, 3.0)?);
            let peer = discover_peer(
                &state.trust,
                &state.identity.device_id(),
                &host_id,
                port,
                timeout,
            )?;
            println!(
                "DISCOVERED device_id={} addr={} name={:?}",
                peer.device_id, peer.addr, peer.name
            );
            Ok((peer.addr.to_string(), host_id))
        }
    }
}

fn cmd_send(dir: &Path, raw: &[String]) -> std::result::Result<(), String> {
    let args = Args::parse(raw, &["text", "device", "discovery-port", "timeout"])?;
    if args.has("help") {
        println!(
            "\
USAGE:
    pigeon send <host-address> --text <text> --device <device-id-or-prefix>
    pigeon send --discover --device <device-id-or-prefix> --text <text> [options]

The host must be running `pigeon host` and must already trust this device.
<host-address> is host:port — a LAN IP, a VPN/Tailscale IP like 100.x.y.z:47823,
or a DNS/DDNS hostname that reaches the host from another network.
  --text <text>          Clipboard text to send (required)
  --device <id>          Host device id or unique prefix (required)
  --discover             Find the host on the local network instead of using an address
  --discovery-port <p>   UDP discovery port for --discover (default {DEFAULT_DISCOVERY_PORT})
  --timeout <seconds>    How long --discover waits for the host (default 3)
"
        );
        return Ok(());
    }
    let Some(text) = args.value("text") else {
        return Err("--text is required".into());
    };
    let mut state = State::load(dir)?;
    let (addr, host_id) = resolve_send_target(&args, &state)?;

    let mut active = connect_trusted_host(&addr, &host_id, &state.identity, &state.trust, now_ms())
        .map_err(|e| format!("trusted connect failed: {e}"))?;
    announce_session(&active);
    let sent_id = send_item(&mut active.session, &mut state, text).map_err(|e| e.to_string())?;
    let mut receiver = FileReceiver::new(state.dir.join("received"));
    serve(&mut active, &mut state, &mut receiver, sent_id).map_err(|e| e.to_string())?;
    receiver.cancel_active();
    let _ = active.session.send(&WireMessage::Goodbye {
        reason: Some("client closing".into()),
    });
    active.session.shutdown();
    state.save_history()?;
    println!("HISTORY_COUNT={}", state.engine.history().len());
    Ok(())
}

fn cmd_send_file(dir: &Path, raw: &[String]) -> std::result::Result<(), String> {
    let args = Args::parse(raw, &["file", "device", "discovery-port", "timeout"])?;
    if args.has("help") {
        println!(
            "\
USAGE:
    pigeon send-file <host-address> --file <path> --device <device-id-or-prefix>
    pigeon send-file --discover --device <device-id-or-prefix> --file <path> [options]

Sends one regular file (up to 50 MiB) over the encrypted session. The receiver
must support file_transfer_v1 and allow files from this device.
<host-address> is host:port — a LAN IP, a VPN/Tailscale IP, or a DNS/DDNS hostname.
  --file <path>          Local file to send (required)
  --device <id>          Host device id or unique prefix (required)
  --discover             Find the host on the local network instead of using an address
  --discovery-port <p>   UDP discovery port for --discover (default {DEFAULT_DISCOVERY_PORT})
  --timeout <seconds>    How long --discover waits for the host (default 3)
"
        );
        return Ok(());
    }
    let Some(file_path) = args.value("file").map(PathBuf::from) else {
        return Err("--file is required".into());
    };
    let state = State::load(dir)?;
    let (addr, host_id) = resolve_send_target(&args, &state)?;
    let mut outgoing =
        OutgoingFile::open(&file_path).map_err(|e| format!("cannot send file: {e}"))?;
    let offer = outgoing.offer().clone();

    let mut active = connect_trusted_host(&addr, &host_id, &state.identity, &state.trust, now_ms())
        .map_err(|e| format!("trusted connect failed: {e}"))?;
    announce_session(&active);
    let outcome = if !active.supports_file_transfer() {
        Err("the peer does not support file transfer (file_transfer_v1 capability missing); update both devices".to_string())
    } else {
        transfer_file(&mut active.session, &offer, &mut outgoing)
    };
    let _ = active.session.send(&WireMessage::Goodbye {
        reason: Some("client closing".into()),
    });
    active.session.shutdown();
    outcome
}

/// Drive one file transfer on an already-admitted session and wait for the
/// receiver's final verdict.
fn transfer_file(
    session: &mut Session,
    offer: &FileOffer,
    outgoing: &mut OutgoingFile,
) -> std::result::Result<(), String> {
    println!(
        "FILE_OFFERED id={} name={:?} size={} blake3={}",
        offer.transfer_id, offer.name, offer.size, offer.blake3
    );
    let _ = io::stdout().flush();
    session
        .send(&outgoing.offer_message())
        .map_err(|e| format!("cannot send file offer: {e}"))?;

    loop {
        match session.recv::<WireMessage>() {
            Ok(WireMessage::FileResponse {
                transfer_id,
                accepted,
                reason,
            }) if transfer_id == offer.transfer_id => {
                if !accepted {
                    let reason = reason.unwrap_or_else(|| "receiver declined".into());
                    println!(
                        "FILE_RESULT id={} ok=false saved_name= reason={}",
                        offer.transfer_id, reason
                    );
                    let _ = io::stdout().flush();
                    return Err(format!("the peer rejected the file: {reason}"));
                }
                println!("FILE_ACCEPTED id={}", offer.transfer_id);
                break;
            }
            Ok(WireMessage::FileResult { ok, reason, .. }) => {
                let reason = reason.unwrap_or_default();
                println!(
                    "FILE_RESULT id={} ok={} saved_name= reason={}",
                    offer.transfer_id, ok, reason
                );
                let _ = io::stdout().flush();
                return Err(format!("file transfer failed: {reason}"));
            }
            Ok(WireMessage::Ping { nonce }) => {
                session
                    .send(&WireMessage::Pong { nonce })
                    .map_err(|e| e.to_string())?;
            }
            Ok(WireMessage::Goodbye { reason }) => {
                return Err(format!(
                    "peer closed the session: {}",
                    reason.unwrap_or_default()
                ));
            }
            Ok(_) => {}
            Err(e) => {
                return Err(format!(
                    "connection lost while waiting for the file response: {e}"
                ));
            }
        }
    }
    let _ = io::stdout().flush();

    let mut chunks = 0u64;
    while let Some(chunk) = outgoing
        .next_chunk()
        .map_err(|e| format!("cannot read the file: {e}"))?
    {
        session
            .send(&chunk)
            .map_err(|e| format!("connection lost while sending file chunks: {e}"))?;
        chunks += 1;
    }
    session
        .send(&outgoing.complete_message())
        .map_err(|e| format!("cannot send file completion: {e}"))?;
    println!(
        "FILE_SENT id={} chunks={} bytes={}",
        offer.transfer_id,
        chunks,
        outgoing.bytes_sent()
    );
    let _ = io::stdout().flush();

    loop {
        match session.recv::<WireMessage>() {
            Ok(WireMessage::FileResult {
                transfer_id,
                ok,
                saved_name,
                reason,
            }) if transfer_id == offer.transfer_id => {
                println!(
                    "FILE_RESULT id={} ok={} saved_name={} reason={}",
                    offer.transfer_id,
                    ok,
                    saved_name.unwrap_or_default(),
                    reason.clone().unwrap_or_default()
                );
                let _ = io::stdout().flush();
                return if ok {
                    Ok(())
                } else {
                    Err(format!(
                        "file transfer failed: {}",
                        reason.unwrap_or_else(|| "receiver reported an error".into())
                    ))
                };
            }
            Ok(WireMessage::Ping { nonce }) => {
                session
                    .send(&WireMessage::Pong { nonce })
                    .map_err(|e| e.to_string())?;
            }
            Ok(WireMessage::Goodbye { reason }) => {
                return Err(format!(
                    "peer closed the session: {}",
                    reason.unwrap_or_default()
                ));
            }
            Ok(_) => {}
            Err(e) => {
                return Err(format!(
                    "connection lost while waiting for the file result: {e}"
                ));
            }
        }
    }
}

fn resolve_device(trust: &TrustStore, prefix: &str) -> std::result::Result<String, String> {
    let matches: Vec<String> = trust
        .devices
        .iter()
        .filter(|d| d.device_id.starts_with(prefix))
        .map(|d| d.device_id.clone())
        .collect();
    match matches.as_slice() {
        [] => Err(format!("no trusted device matches '{prefix}'")),
        [id] => Ok(id.clone()),
        _ => Err(format!("'{prefix}' matches more than one trusted device")),
    }
}

#[allow(dead_code)]
fn unused_platform_helper(value: &str) -> Platform {
    parse_platform(value)
}
