#!/usr/bin/env python3
"""Manual smoke test for the built Windows desktop app (real WebView2 window).

This launches `pastepigeon.exe` against a throwaway data directory, pairs a
`pigeon` CLI node with a seeded identity, then checks the real Windows app:

  1. the app listens on the configured port;
  2. a trusted CLI node can send clipboard text to the running app, which stores
     it in history and writes it to the real Windows clipboard;
  3. copying text locally on Windows is captured into the app's history;
  4. sensitive text (a password assignment) is not captured;
  5. the app does not echo a received item back to the sender;
  6. with sync paused, local copies are not captured and incoming items only
     land in history (the clipboard is left alone);
  7. with auto-reconnect enabled and a remembered address, the app redials a
     trusted CLI host and receives an item from it without any manual action;
  8. with LAN discovery enabled, the app finds a trusted CLI host that answers
     discovery probes (no remembered address) and connects to it on its own;
  9. a normal launch shows a visible main window, while `--hidden` (what the
     Windows startup entry uses) stays out of sight and still syncs;
 10. a CLI node can send a file to the running app: the app accepts it
     (permission permitting), verifies size + BLAKE3 and saves it into its
     `received` folder without touching clipboard history;
 11. with the per-device `receive_files` permission off, the app declines the
     offer and nothing is written;
 12. the app itself can send a file: the real `send_file` command is invoked
     through the live webview (WebView2 remote debugging), streams the chunks
     over the encrypted session, and a CLI host saves and verifies the file;
 13. `list_received_files` reports verified files and hides partials, and
     `send_history_item` re-sends an existing entry without adding another;
 14. text already on the clipboard at startup is imported into local history
     without being broadcast to the connected peer;
 15. IPC rejects unknown themes and privileged web ports, pairing exposes the
     phone-web candidate list, Settings shows the web URLs, and the theme
     choice persists in `settings.json` (never in `localStorage`);
 16. the LAN web server serves the embedded client with CSP and hardening
     headers, `/ws` returns 403 for foreign Origin or non-local Host, and a
     real Noise XX message 1 gets binary message 2 through the WebSocket
     bridge.

Requirements: Windows, an interactive desktop session, and built debug binaries:
    cargo build -p pigeon-cli
    (cd apps/windows && npm install && npm run build)
    cargo build --manifest-path apps/windows/src-tauri/Cargo.toml --features custom-protocol

The `custom-protocol` feature makes the debug exe serve the built frontend from
`dist/` exactly like a release build. Without it the webview points at the
vite dev server (`http://127.0.0.1:1420`) and shows an error page instead of
the app.

Usage:
    python scripts/smoke_windows_app.py [--keep-data]
"""
import base64
import ctypes
import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PIGEON = ROOT / "target" / "debug" / ("pigeon.exe" if os.name == "nt" else "pigeon")
APP = ROOT / "apps" / "windows" / "src-tauri" / "target" / "debug" / (
    "pastepigeon.exe" if os.name == "nt" else "pastepigeon"
)


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def free_udp_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def read_clipboard() -> str:
    user32 = ctypes.windll.user32
    kernel32 = ctypes.windll.kernel32
    user32.OpenClipboard.argtypes = [ctypes.c_void_p]
    user32.OpenClipboard.restype = ctypes.c_int
    user32.GetClipboardData.argtypes = [ctypes.c_uint]
    user32.GetClipboardData.restype = ctypes.c_void_p
    kernel32.GlobalLock.argtypes = [ctypes.c_void_p]
    kernel32.GlobalLock.restype = ctypes.c_void_p
    kernel32.GlobalUnlock.argtypes = [ctypes.c_void_p]
    CF_UNICODETEXT = 13
    for _ in range(20):
        if user32.OpenClipboard(None):
            break
        time.sleep(0.05)
    else:
        raise RuntimeError("could not open the clipboard")
    try:
        handle = user32.GetClipboardData(CF_UNICODETEXT)
        if not handle:
            return ""
        ptr = kernel32.GlobalLock(handle)
        if not ptr:
            return ""
        try:
            return ctypes.wstring_at(ptr)
        finally:
            kernel32.GlobalUnlock(handle)
    finally:
        user32.CloseClipboard()


def write_clipboard(text: str) -> None:
    user32 = ctypes.windll.user32
    kernel32 = ctypes.windll.kernel32
    kernel32.GlobalAlloc.argtypes = [ctypes.c_uint, ctypes.c_size_t]
    kernel32.GlobalAlloc.restype = ctypes.c_void_p
    kernel32.GlobalLock.argtypes = [ctypes.c_void_p]
    kernel32.GlobalLock.restype = ctypes.c_void_p
    kernel32.GlobalUnlock.argtypes = [ctypes.c_void_p]
    kernel32.GlobalFree.argtypes = [ctypes.c_void_p]
    user32.OpenClipboard.argtypes = [ctypes.c_void_p]
    user32.EmptyClipboard.restype = ctypes.c_int
    user32.SetClipboardData.argtypes = [ctypes.c_uint, ctypes.c_void_p]
    user32.SetClipboardData.restype = ctypes.c_void_p
    cf_unicodetext = 13
    gmem_moveable = 0x0002
    data = text.encode("utf-16-le") + b"\x00\x00"
    for _ in range(20):
        if user32.OpenClipboard(None):
            break
        time.sleep(0.05)
    else:
        raise RuntimeError("could not open the clipboard for writing")
    try:
        user32.EmptyClipboard()
        handle = kernel32.GlobalAlloc(gmem_moveable, len(data))
        if not handle:
            raise RuntimeError("GlobalAlloc failed")
        ptr = kernel32.GlobalLock(handle)
        if not ptr:
            kernel32.GlobalFree(handle)
            raise RuntimeError("GlobalLock failed")
        ctypes.memmove(ptr, data, len(data))
        kernel32.GlobalUnlock(handle)
        if not user32.SetClipboardData(cf_unicodetext, handle):
            kernel32.GlobalFree(handle)
            raise RuntimeError("SetClipboardData failed")
    finally:
        user32.CloseClipboard()


def wait_for_port(port: int, proc: subprocess.Popen, timeout: float = 20.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if proc.poll() is not None:
            raise AssertionError(f"app exited early with code {proc.returncode}")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.4):
                return
        except OSError:
            time.sleep(0.2)
    raise AssertionError(f"app did not start listening on port {port}")


def wait_for_clipboard(expected: str, timeout: float = 5.0) -> str:
    deadline = time.time() + timeout
    clip = ""
    while time.time() < deadline:
        clip = read_clipboard()
        if clip == expected:
            return clip
        time.sleep(0.15)
    return clip


def read_history_texts(app_dir: Path) -> list[str]:
    path = app_dir / "history.json"
    for _ in range(5):
        try:
            raw = path.read_text(encoding="utf-8")
            data = json.loads(raw)
            return [entry["item"]["text"] for entry in data.get("entries", [])]
        except (OSError, ValueError, KeyError):
            time.sleep(0.2)
    raise AssertionError("could not read the app's history.json")


def wait_for_history(app_dir: Path, needle: str, timeout: float = 8.0) -> list[str]:
    deadline = time.time() + timeout
    texts: list[str] = []
    while time.time() < deadline:
        if (app_dir / "history.json").exists():
            texts = read_history_texts(app_dir)
            if any(needle in t for t in texts):
                return texts
        time.sleep(0.25)
    raise AssertionError(f"{needle!r} never appeared in app history: {texts}")


def write_settings(app_dir: Path, **overrides) -> None:
    settings = {
        "listen_port": 47823,
        "sensitive_policy": "block",
        "retention_days": 0,
        "sync_paused": False,
        "auto_reconnect": True,
        "known_addrs": {},
        "lan_discovery": True,
        "discovery_port": 47824,
        "web_enabled": False,
        "web_port": 0,
    }
    settings.update(overrides)
    (app_dir / "settings.json").write_text(
        json.dumps(settings, indent=2),
        encoding="utf-8",
    )


def start_app(
    app_dir: Path, log_path: Path, *args: str, env_extra: dict | None = None
) -> subprocess.Popen:
    env = os.environ.copy()
    env["PIGEON_DATA_DIR"] = str(app_dir)
    if env_extra:
        env.update(env_extra)
    log = open(log_path, "w", encoding="utf-8")
    try:
        return subprocess.Popen(
            [str(APP), *args], env=env, stdout=log, stderr=subprocess.STDOUT,
        )
    finally:
        log.close()


class LineCollector(threading.Thread):
    """Collect a process's stdout lines in the background."""

    def __init__(self, proc: subprocess.Popen):
        super().__init__(daemon=True)
        self.lines: list[str] = []
        self.eof = threading.Event()
        self._proc = proc

    def run(self):
        stream = self._proc.stdout
        if stream is None:
            self.eof.set()
            return
        for line in stream:
            self.lines.append(line.rstrip("\r\n"))
        self.eof.set()


def wait_for_collected_line(
    collector: LineCollector, pattern: str, timeout: float = 30.0
) -> re.Match:
    deadline = time.time() + timeout
    while time.time() < deadline:
        for line in collector.lines:
            match = re.search(pattern, line)
            if match:
                return match
        if collector.eof.is_set():
            break
        time.sleep(0.1)
    raise AssertionError(
        f"{pattern!r} never appeared in host output:\n" + "\n".join(collector.lines)
    )


class MiniWs:
    """Minimal RFC 6455 WebSocket client for CDP and the LAN web bridge."""

    def __init__(
        self,
        url: str,
        *,
        host_header: str | None = None,
        origin: str | None = None,
    ):
        assert url.startswith("ws://"), f"unexpected debugger url {url}"
        host_port, path = url[len("ws://"):].split("/", 1)
        host, port = host_port.split(":")
        key = base64.b64encode(os.urandom(16)).decode()
        headers = [
            f"GET /{path} HTTP/1.1",
            f"Host: {host_header or host_port}",
            "Upgrade: websocket",
            "Connection: Upgrade",
            f"Sec-WebSocket-Key: {key}",
            "Sec-WebSocket-Version: 13",
        ]
        if origin is not None:
            headers.append(f"Origin: {origin}")
        sock = socket.create_connection((host, int(port)), timeout=10)
        sock.sendall(("\r\n".join(headers) + "\r\n\r\n").encode())
        buffer = b""
        while b"\r\n\r\n" not in buffer:
            chunk = sock.recv(4096)
            if not chunk:
                break
            buffer += chunk
        status = (
            buffer.split(b"\r\n", 1)[0].decode("ascii", errors="replace")
            if buffer
            else "no response"
        )
        if "101" not in status:
            sock.close()
            raise AssertionError(f"websocket handshake rejected: {status}")
        self._sock = sock
        self._sock.settimeout(30.0)
        self._buffer = buffer.split(b"\r\n\r\n", 1)[1]

    def _read_exact(self, count: int) -> bytes:
        while len(self._buffer) < count:
            chunk = self._sock.recv(4096)
            if not chunk:
                raise AssertionError("websocket closed")
            self._buffer += chunk
        data, self._buffer = self._buffer[:count], self._buffer[count:]
        return data

    def _send_frame(self, opcode: int, payload: bytes) -> None:
        mask = os.urandom(4)
        header = bytearray([0x80 | opcode])
        n = len(payload)
        if n < 126:
            header.append(0x80 | n)
        elif n < 65536:
            header.append(0x80 | 126)
            header += struct.pack(">H", n)
        else:
            header.append(0x80 | 127)
            header += struct.pack(">Q", n)
        header += mask
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self._sock.sendall(bytes(header) + masked)

    def send_text(self, text: str) -> None:
        self._send_frame(0x1, text.encode())

    def send_binary(self, data: bytes) -> None:
        self._send_frame(0x2, data)

    def recv_frame(self) -> tuple[int, bytes]:
        message = b""
        message_opcode: int | None = None
        while True:
            head = self._read_exact(2)
            fin = bool(head[0] & 0x80)
            opcode = head[0] & 0x0F
            masked = bool(head[1] & 0x80)
            length = head[1] & 0x7F
            if length == 126:
                length = struct.unpack(">H", self._read_exact(2))[0]
            elif length == 127:
                length = struct.unpack(">Q", self._read_exact(8))[0]
            mask = self._read_exact(4) if masked else b""
            payload = self._read_exact(length)
            if mask:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
            if opcode == 0x8:  # close
                raise AssertionError("websocket closed by remote")
            if opcode == 0x9:  # ping -> pong (masked)
                self._send_frame(0xA, payload)
                continue
            if opcode == 0xA:  # pong
                continue
            if opcode != 0:
                message_opcode = opcode
            message += payload
            if fin:
                return message_opcode or 0, message

    def recv_text(self) -> str:
        opcode, payload = self.recv_frame()
        assert opcode == 0x1, f"expected a text frame, got opcode {opcode}"
        return payload.decode("utf-8", errors="replace")

    def recv_binary(self) -> bytes:
        opcode, payload = self.recv_frame()
        assert opcode == 0x2, f"expected a binary frame, got opcode {opcode}"
        return payload

    def close(self) -> None:
        try:
            self._sock.close()
        except OSError:
            pass


def cdp_page_websocket(port: int, timeout: float = 20.0) -> MiniWs:
    """Find the app's page target on the local DevTools endpoint."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(
                f"http://127.0.0.1:{port}/json", timeout=2
            ) as response:
                targets = json.loads(response.read().decode())
            for target in targets:
                if target.get("type") == "page" and target.get("webSocketDebuggerUrl"):
                    return MiniWs(target["webSocketDebuggerUrl"])
        except OSError:
            time.sleep(0.25)
    raise AssertionError(f"no DevTools page target appeared on port {port}")


def cdp_evaluate(ws: MiniWs, expression: str) -> object:
    """Evaluate a (promise-returning) JS expression in the real webview and
    return its JSON value."""
    ws.send_text(json.dumps({
        "id": 1,
        "method": "Runtime.evaluate",
        "params": {"expression": expression, "awaitPromise": True, "returnByValue": True},
    }))
    deadline = time.time() + 30.0
    while time.time() < deadline:
        payload = json.loads(ws.recv_text())
        if payload.get("id") == 1:
            if "error" in payload:
                raise AssertionError(f"DevTools error: {payload['error']}")
            result = payload.get("result", {})
            if result.get("exceptionDetails"):
                raise AssertionError(
                    f"webview evaluate threw: {json.dumps(result['exceptionDetails'])}"
                )
            return result.get("result", {}).get("value")
    raise AssertionError("DevTools never answered the evaluate")


def cdp_invoke(ws: MiniWs, command: str, args_json: str) -> str:
    """Run `window.__TAURI__.core.invoke` in the real webview and return the
    resolved string ('OK' or 'ERR:<reason>')."""
    expression = (
        f"window.__TAURI__.core.invoke('{command}', {args_json})"
        ".then(() => 'OK', (e) => 'ERR:' + String(e))"
    )
    return str(cdp_evaluate(ws, expression))


def visible_window_count(pid: int) -> int:
    """Count visible, titled top-level app windows owned by `pid`.

    Tauri/WRY create tiny untitled helper windows (`Tao Thread Event Target`,
    IME windows) that report as visible; they are not user-facing windows.
    """
    import ctypes.wintypes as wt

    user32 = ctypes.windll.user32
    enum_proc = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    user32.EnumWindows.argtypes = [enum_proc, ctypes.c_void_p]
    user32.IsWindowVisible.argtypes = [ctypes.c_void_p]
    user32.IsWindowVisible.restype = ctypes.c_bool
    user32.GetWindowThreadProcessId.argtypes = [
        ctypes.c_void_p, ctypes.POINTER(ctypes.c_ulong),
    ]
    user32.GetWindowTextW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p, ctypes.c_int]
    user32.GetWindowRect.argtypes = [ctypes.c_void_p, ctypes.POINTER(wt.RECT)]
    count = 0

    def callback(hwnd, _lparam):
        nonlocal count
        owner = ctypes.c_ulong()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value != pid or not user32.IsWindowVisible(hwnd):
            return True
        title = ctypes.create_unicode_buffer(256)
        user32.GetWindowTextW(hwnd, title, 256)
        rect = wt.RECT()
        user32.GetWindowRect(hwnd, ctypes.byref(rect))
        if title.value and rect.right - rect.left > 100 and rect.bottom - rect.top > 100:
            count += 1
        return True

    user32.EnumWindows(enum_proc(callback), 0)
    return count


def wait_for_visible_window(proc: subprocess.Popen, timeout: float = 10.0) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if proc.poll() is not None:
            return False
        if visible_window_count(proc.pid) > 0:
            return True
        time.sleep(0.2)
    return False


def stop_app(proc: subprocess.Popen | None) -> None:
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5)


def device_id_of(data_dir: Path) -> str:
    out = subprocess.run(
        [str(PIGEON), "--data-dir", str(data_dir), "info"],
        capture_output=True, text=True, timeout=15, check=True,
    ).stdout
    match = re.search(r"device_id:\s+([0-9a-f]{32})", out)
    assert match, f"could not parse device id from pigeon info:\n{out}"
    return match.group(1)


def main() -> int:
    keep = "--keep-data" in sys.argv
    for binary in (PIGEON, APP):
        if not binary.exists():
            sys.exit(f"missing binary: {binary}")

    root = Path(tempfile.mkdtemp(prefix="pigeon-winapp-"))
    seed_dir = root / "seed"
    cli_dir = root / "cli"
    app_dir = root / "appdata"
    logs: list[Path] = []
    app_proc: subprocess.Popen | None = None
    stray_hosts: list[subprocess.Popen] = []
    original_clipboard = ""
    try:
        original_clipboard = read_clipboard()
    except Exception as error:  # pragma: no cover - depends on the desktop
        print(f"[warn] could not snapshot the clipboard: {error}")

    try:
        # ---- 1. Create a paired identity with two CLI nodes; the app adopts
        # the host identity and trust store.
        seed_port = free_port()
        host = subprocess.Popen(
            [str(PIGEON), "--data-dir", str(seed_dir), "host", "--bind",
             f"127.0.0.1:{seed_port}", "--pair", "--yes", "--once", "--ttl", "120",
             "--name", "Smoke PC"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        uri = None
        deadline = time.time() + 15
        assert host.stdout is not None
        while time.time() < deadline:
            line = host.stdout.readline()
            if not line:
                break
            match = re.search(r"^PAIRING_URI=(\S+)", line)
            if match:
                uri = match.group(1)
                break
        assert uri, "seed host did not print a pairing URI"
        # `--send` also makes the joining CLI exit after its item is acked,
        # which in turn lets the one-shot host finish its session.
        joined = subprocess.run(
            [str(PIGEON), "--data-dir", str(cli_dir), "join", uri, "--yes",
             "--name", "Smoke Phone", "--send", "seed-pair"],
            capture_output=True, text=True, timeout=30,
        )
        host_out, _ = host.communicate(timeout=30)
        assert joined.returncode == 0, joined.stdout + joined.stderr
        assert host.returncode == 0, (host_out or "")
        host_id = device_id_of(seed_dir)
        cli_id = device_id_of(cli_dir)
        print(f"[ok] seeded paired identity {host_id[:8]}…")

        app_dir.mkdir(parents=True, exist_ok=True)
        for name in ("identity.json", "trust.json"):
            shutil.copyfile(seed_dir / name, app_dir / name)
        app_port = free_port()
        write_settings(app_dir, listen_port=app_port)

        # ---- 2. Launch the real app and check normal sync.
        log1 = root / "app1.log"
        logs.append(log1)
        app_proc = start_app(app_dir, log1)
        wait_for_port(app_port, app_proc)
        assert wait_for_visible_window(app_proc), "main window was not shown on a normal launch"
        print(f"[ok] PastePigeon desktop app is listening on 127.0.0.1:{app_port} (window shown)")

        # ---- 3. CLI -> app: encrypted send, stored + applied to Windows clipboard.
        payload = "smoke-from-cli-" + os.urandom(4).hex()
        sent = subprocess.run(
            [str(PIGEON), "--data-dir", str(cli_dir), "send",
             f"127.0.0.1:{app_port}", "--device", host_id, "--text", payload],
            capture_output=True, text=True, timeout=40,
        )
        assert sent.returncode == 0, sent.stdout + sent.stderr
        assert "status=stored" in sent.stdout, sent.stdout
        assert "[clipboard]" not in sent.stdout, f"app echoed the item back:\n{sent.stdout}"
        texts = wait_for_history(app_dir, payload)
        print(f"[ok] CLI -> app: stored in history ({len(texts)} entries) and acked")

        clip = wait_for_clipboard(payload)
        assert clip == payload, f"Windows clipboard is {clip!r}, expected {payload!r}"
        print("[ok] received text was placed on the real Windows clipboard")

        # Give the watcher a few polls to (not) re-capture the applied item.
        time.sleep(1.2)
        texts = read_history_texts(app_dir)
        assert sum(1 for t in texts if t == payload) == 1, texts
        print("[ok] watcher did not re-capture the auto-applied clipboard item")

        # ---- 4. Local Windows copy -> app history.
        local_text = "local-copy-" + os.urandom(4).hex()
        write_clipboard(local_text)
        texts = wait_for_history(app_dir, local_text)
        print(f"[ok] local Windows copy captured into history ({len(texts)} entries)")

        # ---- 5. Sensitive content is not captured.
        secret = "password = hunter2-" + os.urandom(3).hex()
        write_clipboard(secret)
        time.sleep(1.6)
        texts = read_history_texts(app_dir)
        token = secret.split("=", 1)[1].strip()
        assert all(token not in t for t in texts), f"sensitive text was stored: {texts}"
        assert all(secret not in t for t in texts), "sensitive text was stored"
        print("[ok] sensitive clipboard content was not saved")

        # ---- 6. State files exist on disk where the UI reads them.
        assert (app_dir / "history.json").exists()
        assert (app_dir / "trust.json").exists()
        assert (app_dir / "identity.json").exists()
        print("[ok] app state persisted under its data directory")
        stop_app(app_proc)
        app_proc = None

        # ---- 7. Paused sync: local copies are ignored and incoming items are
        # saved to history without touching the clipboard.
        paused_port = free_port()
        write_settings(app_dir, listen_port=paused_port, sync_paused=True)
        log2 = root / "app2.log"
        logs.append(log2)
        app_proc = start_app(app_dir, log2)
        wait_for_port(paused_port, app_proc)

        paused_local = "paused-local-" + os.urandom(4).hex()
        write_clipboard(paused_local)
        time.sleep(1.6)
        history_before_pause = read_history_texts(app_dir)
        assert all(paused_local not in t for t in history_before_pause), history_before_pause

        paused_remote = "paused-remote-" + os.urandom(4).hex()
        sent = subprocess.run(
            [str(PIGEON), "--data-dir", str(cli_dir), "send",
             f"127.0.0.1:{paused_port}", "--device", host_id, "--text", paused_remote],
            capture_output=True, text=True, timeout=40,
        )
        assert sent.returncode == 0, sent.stdout + sent.stderr
        assert "status=stored" in sent.stdout, sent.stdout
        wait_for_history(app_dir, paused_remote)
        assert read_clipboard() == paused_local, (
            f"paused app replaced the clipboard: {read_clipboard()!r}"
        )
        print("[ok] paused sync ignored a local copy and only saved the incoming item to history")
        stop_app(app_proc)
        app_proc = None

        # ---- 8. Auto-reconnect: seed a remembered address for the trusted CLI
        # identity, start a trusted CLI host, and let the app dial it on its own.
        cli_port = free_port()
        auto_payload = "auto-reconnect-" + os.urandom(4).hex()
        cli_host = subprocess.Popen(
            [str(PIGEON), "--data-dir", str(cli_dir), "host",
             "--bind", f"127.0.0.1:{cli_port}", "--send", auto_payload, "--once"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        assert cli_host.stdout is not None
        listening = False
        deadline = time.time() + 10
        while time.time() < deadline:
            line = cli_host.stdout.readline()
            if not line:
                break
            if line.startswith("LISTENING"):
                listening = True
                break
        assert listening, "CLI host did not start listening"

        auto_port = free_port()
        write_settings(
            app_dir,
            listen_port=auto_port,
            sync_paused=False,
            auto_reconnect=True,
            lan_discovery=False,
            known_addrs={cli_id: f"127.0.0.1:{cli_port}"},
        )
        log3 = root / "app3.log"
        logs.append(log3)
        app_proc = start_app(app_dir, log3)
        wait_for_port(auto_port, app_proc)

        try:
            host_out, _ = cli_host.communicate(timeout=40)
        except subprocess.TimeoutExpired:
            cli_host.kill()
            host_out, _ = cli_host.communicate()
            raise AssertionError(f"app never auto-reconnected to the CLI host:\n{host_out}")
        assert cli_host.returncode == 0, host_out
        assert "SESSION_CLOSED" in (host_out or ""), host_out
        wait_for_history(app_dir, auto_payload)
        clip = wait_for_clipboard(auto_payload)
        assert clip == auto_payload, f"Windows clipboard is {clip!r}, expected {auto_payload!r}"
        print("[ok] auto-reconnect redialled the trusted CLI host and received an encrypted item")
        stop_app(app_proc)
        app_proc = None

        # ---- 9. LAN discovery: no remembered address and no manual connect.
        # A trusted CLI host answers UDP probes; the app broadcasts a probe on
        # its own, gets the announcement, and dials the host.
        cli_port = free_port()
        discovery_port = free_udp_port()
        discovered_payload = "lan-discovery-" + os.urandom(4).hex()
        cli_host = subprocess.Popen(
            [str(PIGEON), "--data-dir", str(cli_dir), "host",
             "--bind", f"0.0.0.0:{cli_port}", "--discover",
             "--discovery-port", str(discovery_port), "--send", discovered_payload,
             "--once"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        assert cli_host.stdout is not None
        listening = False
        deadline = time.time() + 10
        while time.time() < deadline:
            line = cli_host.stdout.readline()
            if not line:
                break
            if line.startswith("LISTENING"):
                listening = True
                break
        assert listening, "CLI discovery host did not start listening"

        discovery_app_port = free_port()
        write_settings(
            app_dir,
            listen_port=discovery_app_port,
            sync_paused=False,
            auto_reconnect=True,
            lan_discovery=True,
            discovery_port=discovery_port,
            known_addrs={},
        )
        log4 = root / "app4.log"
        logs.append(log4)
        app_proc = start_app(app_dir, log4)
        wait_for_port(discovery_app_port, app_proc)

        try:
            host_out, _ = cli_host.communicate(timeout=40)
        except subprocess.TimeoutExpired:
            cli_host.kill()
            host_out, _ = cli_host.communicate()
            raise AssertionError(
                f"app never discovered and connected to the CLI host:\n{host_out}"
            )
        assert cli_host.returncode == 0, host_out
        assert "SESSION_CLOSED" in (host_out or ""), host_out
        wait_for_history(app_dir, discovered_payload)
        clip = wait_for_clipboard(discovered_payload)
        assert clip == discovered_payload, (
            f"Windows clipboard is {clip!r}, expected {discovered_payload!r}"
        )
        print("[ok] LAN discovery: app found the trusted CLI host and received an encrypted item")
        stop_app(app_proc)
        app_proc = None

        # ---- 10. Hidden startup: `--hidden` is what the Windows startup entry
        # stores. No visible window may appear, but sync must keep working.
        hidden_port = free_port()
        write_settings(
            app_dir,
            listen_port=hidden_port,
            sync_paused=False,
            auto_reconnect=False,
            lan_discovery=False,
            known_addrs={},
        )
        log5 = root / "app5.log"
        logs.append(log5)
        app_proc = start_app(app_dir, log5, "--hidden")
        wait_for_port(hidden_port, app_proc)
        time.sleep(2.0)
        assert visible_window_count(app_proc.pid) == 0, (
            "app launched with --hidden still showed a visible window"
        )
        hidden_payload = "hidden-startup-" + os.urandom(4).hex()
        sent = subprocess.run(
            [str(PIGEON), "--data-dir", str(cli_dir), "send",
             f"127.0.0.1:{hidden_port}", "--device", host_id, "--text", hidden_payload],
            capture_output=True, text=True, timeout=40,
        )
        assert sent.returncode == 0, sent.stdout + sent.stderr
        assert "status=stored" in sent.stdout, sent.stdout
        wait_for_history(app_dir, hidden_payload)
        clip = wait_for_clipboard(hidden_payload)
        assert clip == hidden_payload, (
            f"Windows clipboard is {clip!r}, expected {hidden_payload!r}"
        )
        print("[ok] --hidden startup stayed out of sight and still synced an encrypted item")
        stop_app(app_proc)
        app_proc = None

        # ---- 11. CLI sends a file to the app: permission on, multi-chunk
        # transfer accepted, size + BLAKE3 verified, saved to `received`,
        # never enters clipboard history.
        file_port = free_port()
        write_settings(
            app_dir,
            listen_port=file_port,
            sync_paused=False,
            auto_reconnect=False,
            lan_discovery=False,
            known_addrs={},
        )
        outbox = root / "outbox"
        outbox.mkdir(exist_ok=True)
        big_path = outbox / "photo.bin"
        big_data = os.urandom(2 * 45056 + 1234)  # two full chunks + a partial one
        big_path.write_bytes(big_data)

        log6 = root / "app6.log"
        logs.append(log6)
        app_proc = start_app(app_dir, log6)
        wait_for_port(file_port, app_proc)
        sent_file = subprocess.run(
            [str(PIGEON), "--data-dir", str(cli_dir), "send-file",
             f"127.0.0.1:{file_port}", "--device", host_id, "--file", str(big_path)],
            capture_output=True, text=True, timeout=60,
        )
        assert sent_file.returncode == 0, sent_file.stdout + sent_file.stderr
        assert "FILE_ACCEPTED" in sent_file.stdout, sent_file.stdout
        assert "chunks=3" in sent_file.stdout, sent_file.stdout
        assert "ok=true" in sent_file.stdout, sent_file.stdout
        assert "saved_name=photo.bin" in sent_file.stdout, sent_file.stdout
        saved = app_dir / "received" / "photo.bin"
        assert saved.exists(), "app did not save the received file"
        assert saved.read_bytes() == big_data, "received file content differs"
        leftovers = [p.name for p in (app_dir / "received").glob("*.part")]
        assert not leftovers, f"temporary part files left behind: {leftovers}"
        assert all("photo.bin" not in t for t in read_history_texts(app_dir)), (
            "received file leaked into clipboard history"
        )
        print("[ok] CLI -> app: 3-chunk file accepted, verified and saved to received/")
        stop_app(app_proc)
        app_proc = None

        # ---- 12. Permission off: the app must decline and write nothing.
        trust_path = app_dir / "trust.json"
        trust = json.loads(trust_path.read_text(encoding="utf-8"))
        for device in trust.get("devices", []):
            if device.get("device_id") == cli_id:
                device.setdefault("permissions", {})["receive_files"] = False
        trust_path.write_text(json.dumps(trust, indent=2), encoding="utf-8")

        reject_port = free_port()
        write_settings(
            app_dir,
            listen_port=reject_port,
            sync_paused=False,
            auto_reconnect=False,
            lan_discovery=False,
            known_addrs={},
        )
        log7 = root / "app7.log"
        logs.append(log7)
        app_proc = start_app(app_dir, log7)
        wait_for_port(reject_port, app_proc)
        rejected = subprocess.run(
            [str(PIGEON), "--data-dir", str(cli_dir), "send-file",
             f"127.0.0.1:{reject_port}", "--device", host_id, "--file", str(big_path)],
            capture_output=True, text=True, timeout=60,
        )
        assert rejected.returncode != 0, (
            f"send-file should fail when the app declines:\n{rejected.stdout}"
        )
        assert "rejected the file" in rejected.stdout + rejected.stderr, (
            rejected.stdout + rejected.stderr
        )
        assert "disabled" in rejected.stdout + rejected.stderr, (
            rejected.stdout + rejected.stderr
        )
        assert not (app_dir / "received" / "photo (1).bin").exists(), (
            "app saved a file despite receive_files being disabled"
        )
        print("[ok] CLI -> app: file offer declined when receive_files is off")

        # Restore the permission for later runs.
        for device in trust.get("devices", []):
            if device.get("device_id") == cli_id:
                device["permissions"]["receive_files"] = True
        trust_path.write_text(json.dumps(trust, indent=2), encoding="utf-8")
        stop_app(app_proc)
        app_proc = None

        # ---- 13. App sends a file: a CLI host listens, the app auto-connects,
        # and the real `send_file` command is invoked through the live webview
        # via WebView2 remote debugging. The CLI host saves + verifies the file.
        cli_recv = root / "clirecv"
        cli_host_port = free_port()
        cli_host = subprocess.Popen(
            [str(PIGEON), "--data-dir", str(cli_dir), "host",
             "--bind", f"127.0.0.1:{cli_host_port}", "--save-dir", str(cli_recv),
             "--name", "Smoke Phone"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        stray_hosts.append(cli_host)
        host_lines = LineCollector(cli_host)
        host_lines.start()
        wait_for_collected_line(host_lines, r"^LISTENING", timeout=15)

        send_port = free_port()
        cdp_port = free_port()
        web_port = free_port()
        write_settings(
            app_dir,
            listen_port=send_port,
            sync_paused=False,
            auto_reconnect=True,
            lan_discovery=False,
            known_addrs={cli_id: f"127.0.0.1:{cli_host_port}"},
            web_enabled=True,
            web_port=web_port,
        )
        startup_text = "startup-copy-" + os.urandom(4).hex()
        write_clipboard(startup_text)
        log8 = root / "app8.log"
        logs.append(log8)
        app_proc = start_app(
            app_dir, log8,
            env_extra={"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": f"--remote-debugging-port={cdp_port}"},
        )
        wait_for_port(send_port, app_proc)
        wait_for_collected_line(host_lines, r"^SESSION_ESTABLISHED", timeout=30)
        wait_for_history(app_dir, startup_text)
        time.sleep(0.8)
        assert not any(
            line.startswith(f"[clipboard] {startup_text}") for line in host_lines.lines
        ), "startup clipboard was broadcast to the trusted peer"
        print("[ok] startup clipboard imported into local history without broadcasting")

        out_path = outbox / "app-report.bin"
        out_data = os.urandom(3 * 45056 + 4321)  # four chunks
        out_path.write_bytes(out_data)

        ws = cdp_page_websocket(cdp_port)
        try:
            outcome = cdp_invoke(
                ws, "send_file",
                json.dumps({"deviceId": cli_id, "path": str(out_path)}),
            )
            assert outcome == "OK", f"send_file command failed in the webview: {outcome}"
            wait_for_collected_line(host_lines, r"^FILE_SAVED", timeout=30)
            assert "FILE_FAILED" not in "\n".join(host_lines.lines), "\n".join(host_lines.lines)
            received = cli_recv / "app-report.bin"
            assert received.read_bytes() == out_data, "CLI received different bytes"
            print(
                "[ok] app -> CLI: file sent from the real app UI command and verified by the CLI host"
            )

            # ---- 14. New UI-facing commands through the live webview:
            # `list_received_files` reports the verified file from phase 11,
            # and `send_history_item` re-sends an existing history entry to
            # the connected CLI host without adding a new history entry.
            received_json = cdp_evaluate(
                ws,
                "window.__TAURI__.core.invoke('list_received_files')"
                ".then((files) => JSON.stringify(files))",
            )
            received_files = json.loads(str(received_json))
            photo = next((f for f in received_files if f.get("name") == "photo.bin"), None)
            assert photo is not None, f"list_received_files missed photo.bin: {received_files}"
            assert photo.get("size") == len(big_data), f"wrong size reported: {photo}"
            assert isinstance(photo.get("modified_at_ms"), int), photo
            assert all(not f["name"].endswith(".part") for f in received_files), received_files
            print("[ok] list_received_files reports the verified photo.bin and hides partials")

            # Pick the entry copied locally on the app in phase 4: a peer only
            # accepts items whose origin is the authenticated sender, so a
            # remote-originated entry would rightly be rejected by the CLI.
            history_json = cdp_evaluate(
                ws,
                "window.__TAURI__.core.invoke('get_history')"
                ".then((items) => JSON.stringify(items.map((i) => ({"
                "id: i.id, text: i.text, source: i.source}))))",
            )
            history_items = json.loads(str(history_json))
            target = next(
                (
                    i
                    for i in history_items
                    if i.get("source") == "local" and "local-copy-" in i["text"]
                ),
                None,
            )
            assert target is not None, f"no locally-originated history entry: {history_items}"
            before_count = len(history_items)
            outcome = cdp_invoke(ws, "send_history_item", json.dumps({"id": target["id"]}))
            assert outcome == "OK", f"send_history_item failed in the webview: {outcome}"
            snippet = target["text"].splitlines()[0][:80]
            wait_for_collected_line(
                host_lines, rf"^\[clipboard\] {re.escape(snippet)}", timeout=20
            )
            after_count = cdp_evaluate(
                ws,
                "window.__TAURI__.core.invoke('get_history')"
                ".then((items) => JSON.stringify(items.length))",
            )
            assert int(str(after_count)) == before_count, (
                f"send_history_item changed history count: {before_count} -> {after_count}"
            )
            print("[ok] send_history_item re-sent an existing history entry without adding one")

            # Backend validation through the real IPC bridge: invalid theme and
            # privileged web ports are refused without changing live settings.
            bad_theme = cdp_invoke(ws, "set_theme", json.dumps({"theme": "neon"}))
            assert bad_theme.startswith("ERR:"), bad_theme
            bad_port = cdp_invoke(
                ws,
                "set_settings",
                json.dumps({
                    "sensitivePolicy": "block",
                    "retentionDays": 0,
                    "webEnabled": None,
                    "webPort": 80,
                }),
            )
            assert bad_port.startswith("ERR:"), bad_port
            print("[ok] IPC rejects unknown themes and privileged web ports")

            # The pairing window now carries every candidate phone-web link
            # (with QR SVGs) matching the running web server's addresses.
            outcome = cdp_invoke(ws, "open_pairing", json.dumps({"ttlSecs": 60}))
            assert outcome == "OK", f"open_pairing failed in the webview: {outcome}"
            pairing_json = cdp_evaluate(
                ws,
                "window.__TAURI__.core.invoke('get_status')"
                ".then((s) => JSON.stringify({webUrls: s.web_urls, pairing: s.pairing}))",
            )
            pairing_status = json.loads(str(pairing_json))
            pairing = pairing_status.get("pairing")
            assert pairing is not None, pairing_status
            candidates = pairing.get("web_candidates") or []
            assert candidates, pairing
            assert candidates[0]["url"] == pairing["web_url"], pairing
            assert any(
                c["url"].startswith("http://") and f":{web_port}/#pair=" in c["url"]
                for c in candidates
            ), candidates
            assert all(c.get("qr_svg") and "<svg" in c["qr_svg"] for c in candidates), candidates
            assert pairing_status["webUrls"], pairing_status
            assert all(u.startswith("http://") for u in pairing_status["webUrls"]), pairing_status
            outcome = cdp_invoke(ws, "close_pairing", "{}")
            assert outcome == "OK", f"close_pairing failed in the webview: {outcome}"
            print(
                f"[ok] pairing exposes {len(candidates)} phone-web candidate(s) with QR codes"
            )

            # ---- 15. The embedded React UI renders the refreshed workspace and
            # its new interactions work in the real webview: stat cards,
            # command palette (Ctrl+K trigger), view navigation, received-files
            # list and the theme switch persisted through the backend.
            ui_json = cdp_evaluate(
                ws,
                """(async () => {
                    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
                    const out = {};
                    out.title = (document.querySelector('.page-head h1') || {}).textContent || '';
                    out.stats = document.querySelectorAll('.stat-card').length;
                    out.hasCmdTrigger = !!document.querySelector('.cmd-trigger');
                    document.querySelector('.cmd-trigger').click();
                    await sleep(250);
                    out.paletteOpen = !!document.querySelector('.palette');
                    out.paletteItems = document.querySelectorAll('.palette-item').length;
                    out.paletteGroups = Array.from(
                        document.querySelectorAll('.palette-group-label')
                    ).map((el) => el.textContent);
                    const input = document.querySelector('.palette-input-row input');
                    if (input) {
                        input.dispatchEvent(
                            new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })
                        );
                    }
                    await sleep(250);
                    out.paletteClosed = !document.querySelector('.palette');
                    const navButtons = Array.from(document.querySelectorAll('.nav-item'));
                    const devicesNav = navButtons.find(
                        (b) => (b.textContent || '').includes('Devices')
                    );
                    if (devicesNav) devicesNav.click();
                    await sleep(300);
                    out.devicesHeading =
                        (document.querySelector('.page-head h1') || {}).textContent || '';
                    out.deviceCards = document.querySelectorAll('.device-card').length;
                    out.hasDropzone = !!document.querySelector('.dropzone');
                    const settingsNav = navButtons.find(
                        (b) => (b.textContent || '').includes('Settings')
                    );
                    if (settingsNav) settingsNav.click();
                    await sleep(300);
                    out.settingsHeading =
                        (document.querySelector('.page-head h1') || {}).textContent || '';
                    out.webUrlsShown = Array.from(document.querySelectorAll('.settings-view .mono'))
                        .map((el) => el.textContent || '')
                        .filter((text) => text.startsWith('http://'));
                    let rows = [];
                    for (let i = 0; i < 25; i++) {
                        rows = Array.from(document.querySelectorAll('.file-row strong'))
                            .map((el) => el.textContent);
                        if (rows.length) break;
                        await sleep(100);
                    }
                    out.receivedRows = rows;
                    // The real WebView2 profile is shared across runs; an older
                    // alpha may have left the legacy localStorage key behind.
                    // Clear it first so we can prove this build never writes it.
                    localStorage.removeItem('pigeon-theme');
                    const themeCards = Array.from(document.querySelectorAll('.theme-card'));
                    out.themeCards = themeCards.length;
                    if (themeCards[2]) themeCards[2].click();
                    await sleep(150);
                    let darkPersisted = false;
                    for (let i = 0; i < 30; i++) {
                        const s = await window.__TAURI__.core.invoke('get_status');
                        if (s.settings && s.settings.theme === 'dark') {
                            darkPersisted = true;
                            break;
                        }
                        await sleep(100);
                    }
                    await sleep(150);
                    out.darkApplied = document.documentElement.dataset.theme === 'dark';
                    out.darkPersisted = darkPersisted;
                    out.themeLocalStorage = localStorage.getItem('pigeon-theme');
                    return JSON.stringify(out);
                })()""",
            )
            ui = json.loads(str(ui_json))
            assert ui["title"] == "Clipboard", ui
            assert ui["stats"] == 4, ui
            assert ui["hasCmdTrigger"], ui
            assert ui["paletteOpen"] and ui["paletteItems"] >= 5, ui
            assert "Navigate" in ui["paletteGroups"], ui
            assert ui["paletteClosed"], ui
            assert ui["devicesHeading"] == "Devices", ui
            assert ui["deviceCards"] >= 1 and ui["hasDropzone"], ui
            assert ui["settingsHeading"] == "Settings", ui
            assert any(f":{web_port}/" in url for url in ui["webUrlsShown"]), ui
            assert "photo.bin" in ui["receivedRows"], ui
            assert ui["themeCards"] == 3, ui
            assert ui["darkApplied"] and ui["darkPersisted"], ui
            assert ui["themeLocalStorage"] is None, ui
            saved_settings = json.loads((app_dir / "settings.json").read_text(encoding="utf-8"))
            assert saved_settings.get("theme") == "dark", saved_settings

            system_json = cdp_evaluate(
                ws,
                """(async () => {
                    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
                    const cards = Array.from(document.querySelectorAll('.theme-card'));
                    if (cards[0]) cards[0].click();
                    await sleep(150);
                    let persisted = false;
                    for (let i = 0; i < 30; i++) {
                        const s = await window.__TAURI__.core.invoke('get_status');
                        if (s.settings && s.settings.theme === 'system') {
                            persisted = true;
                            break;
                        }
                        await sleep(100);
                    }
                    await sleep(150);
                    return JSON.stringify({
                        systemRestored: !document.documentElement.dataset.theme,
                        systemPersisted: persisted,
                        themeLocalStorage: localStorage.getItem('pigeon-theme'),
                    });
                })()""",
            )
            system_ui = json.loads(str(system_json))
            assert system_ui["systemRestored"] and system_ui["systemPersisted"], system_ui
            assert system_ui["themeLocalStorage"] is None, system_ui
            saved_settings = json.loads((app_dir / "settings.json").read_text(encoding="utf-8"))
            assert saved_settings.get("theme") == "system", saved_settings
            print(
                "[ok] UI: command palette, navigation, received-files list and backend-persisted theme work"
            )

            # ---- 16. LAN web server: embedded page + assets with hardened
            # headers, Origin/Host checks on /ws, and a real Noise XX message 1
            # answered with binary message 2 through the WebSocket bridge.
            status_json = cdp_evaluate(
                ws,
                "window.__TAURI__.core.invoke('get_status')"
                ".then((s) => JSON.stringify({webUrl: s.web_url, webUrls: s.web_urls}))",
            )
            web_status = json.loads(str(status_json))
            assert web_status["webUrls"], f"web server did not report URLs: {web_status}"
            assert web_status["webUrl"] == web_status["webUrls"][0], web_status
            assert web_status["webUrl"].endswith(f":{web_port}/"), web_status

            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
            for path, expected_type, marker in (
                ("/", "text/html", b'<div id="root">'),
                ("/index.html", "text/html", b"PastePigeon"),
                ("/app.js", "javascript", b"Noise_XX_25519_ChaChaPoly_BLAKE2s"),
                ("/app.css", "text/css", b":root"),
            ):
                with opener.open(f"http://127.0.0.1:{web_port}{path}", timeout=10) as resp:
                    assert resp.status == 200, (path, resp.status)
                    headers = {k.lower(): v for k, v in resp.headers.items()}
                    body = resp.read()
                assert expected_type in headers.get("content-type", ""), (path, headers)
                assert marker in body, f"{path} is missing its expected marker"
                assert headers.get("cache-control") == "no-store", (path, headers)
                assert headers.get("x-content-type-options") == "nosniff", (path, headers)
                assert headers.get("x-frame-options") == "DENY", (path, headers)
                assert headers.get("referrer-policy") == "no-referrer", (path, headers)
                csp = headers.get("content-security-policy", "")
                assert "default-src 'self'" in csp and "frame-ancestors 'none'" in csp, (
                    path,
                    csp,
                )
                assert headers.get("cross-origin-opener-policy") == "same-origin", (path, headers)
                assert headers.get("cross-origin-resource-policy") == "same-origin", (path, headers)
            print("[ok] web server serves embedded assets with CSP and hardening headers")

            def ws_reject(host_header: str, origin: str | None) -> str:
                key = base64.b64encode(os.urandom(16)).decode()
                lines = [
                    "GET /ws HTTP/1.1",
                    f"Host: {host_header}",
                    "Upgrade: websocket",
                    "Connection: Upgrade",
                    f"Sec-WebSocket-Key: {key}",
                    "Sec-WebSocket-Version: 13",
                ]
                if origin is not None:
                    lines.append(f"Origin: {origin}")
                with socket.create_connection(("127.0.0.1", web_port), timeout=10) as sock:
                    sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
                    data = b""
                    while b"\r\n" not in data:
                        chunk = sock.recv(4096)
                        if not chunk:
                            break
                        data += chunk
                return data.split(b"\r\n", 1)[0].decode("ascii", errors="replace")

            for host_header, origin in (
                (f"127.0.0.1:{web_port}", "http://evil.example"),
                (f"evil.example:{web_port}", None),
                (f"evil.example:{web_port}", f"http://evil.example:{web_port}"),
                (f"127.0.0.1:{web_port}", f"http://127.0.0.1:{web_port + 1}"),
            ):
                status_line = ws_reject(host_header, origin)
                assert "403" in status_line, (host_header, origin, status_line)
            print("[ok] web /ws rejects foreign Origin and non-local Host with 403")

            noise_ws = MiniWs(
                f"ws://127.0.0.1:{web_port}/ws",
                origin=f"http://127.0.0.1:{web_port}",
            )
            try:
                alice_pub = bytes.fromhex(
                    "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"
                )
                noise_ws.send_binary(struct.pack(">I", len(alice_pub)) + alice_pub)
                reply = b""
                for _ in range(8):
                    reply += noise_ws.recv_binary()
                    if len(reply) >= 4 and len(reply) >= 4 + struct.unpack(">I", reply[:4])[0]:
                        break
            finally:
                noise_ws.close()
            assert len(reply) > 4, f"Noise handshake reply too short: {len(reply)}"
            reply_len = struct.unpack(">I", reply[:4])[0]
            assert reply_len == len(reply) - 4, (reply_len, len(reply))
            assert reply_len >= 64, f"unexpected Noise message 2 length: {reply_len}"
            print(
                f"[ok] web /ws bridged a real Noise XX handshake (binary message 2, {reply_len} bytes)"
            )
        finally:
            ws.close()

        stop_app(app_proc)
        app_proc = None
        cli_host.kill()
        cli_host.wait(timeout=10)

        print("WINDOWS APP SMOKE TEST PASSED")
        return 0
    except Exception as error:
        print(f"[fail] {error}")
        for path in logs:
            if path.exists():
                print(f"---- {path.name} ----")
                print(path.read_text(encoding="utf-8", errors="replace")[-2000:])
        return 1
    finally:
        stop_app(app_proc)
        for host in stray_hosts:
            if host.poll() is None:
                host.kill()
                try:
                    host.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
        try:
            if original_clipboard:
                write_clipboard(original_clipboard)
        except Exception:
            pass
        if keep:
            print(f"kept data in {root}")
        else:
            shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
