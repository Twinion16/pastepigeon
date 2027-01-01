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
     Windows startup entry uses) stays out of sight and still syncs.

Requirements: Windows, an interactive desktop session, and built debug binaries:
    cargo build -p pigeon-cli
    cargo build --manifest-path apps/windows/src-tauri/Cargo.toml
    (cd apps/windows && npm install && npm run build)

Usage:
    python scripts/smoke_windows_app.py [--keep-data]
"""
import ctypes
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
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
    }
    settings.update(overrides)
    (app_dir / "settings.json").write_text(
        json.dumps(settings, indent=2),
        encoding="utf-8",
    )


def start_app(app_dir: Path, log_path: Path, *args: str) -> subprocess.Popen:
    env = os.environ.copy()
    env["PIGEON_DATA_DIR"] = str(app_dir)
    log = open(log_path, "w", encoding="utf-8")
    try:
        return subprocess.Popen(
            [str(APP), *args], env=env, stdout=log, stderr=subprocess.STDOUT,
        )
    finally:
        log.close()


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
