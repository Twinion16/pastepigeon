#!/usr/bin/env python3
"""Manual smoke test for the built Windows desktop app (real WebView2 window).

This launches `pastepigeon.exe` against a throwaway data directory, pairs a
`pigeon` CLI node with a seeded identity, then checks the real Windows app:

  1. the app listens on the configured port;
  2. a trusted CLI node can send clipboard text to the running app, which stores
     it in history and writes it to the real Windows clipboard;
  3. copying text locally on Windows is captured into the app's history;
  4. sensitive text (a password assignment) is not captured;
  5. the app does not echo a received item back to the sender.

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


def main() -> int:
    keep = "--keep-data" in sys.argv
    for binary in (PIGEON, APP):
        if not binary.exists():
            sys.exit(f"missing binary: {binary}")

    root = Path(tempfile.mkdtemp(prefix="pigeon-winapp-"))
    seed_dir = root / "seed"
    cli_dir = root / "cli"
    app_dir = root / "appdata"
    log_path = root / "app.log"
    app_proc = None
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
        host_id = re.search(
            r"device_id:\s+([0-9a-f]{32})",
            subprocess.run(
                [str(PIGEON), "--data-dir", str(seed_dir), "info"],
                capture_output=True, text=True, timeout=15,
            ).stdout,
        ).group(1)
        print(f"[ok] seeded paired identity {host_id[:8]}…")

        app_dir.mkdir(parents=True, exist_ok=True)
        for name in ("identity.json", "trust.json"):
            shutil.copyfile(seed_dir / name, app_dir / name)
        app_port = free_port()
        (app_dir / "settings.json").write_text(
            json.dumps({
                "listen_port": app_port,
                "sensitive_policy": "block",
                "retention_days": 0,
            }),
            encoding="utf-8",
        )

        # ---- 2. Launch the real app.
        env = os.environ.copy()
        env["PIGEON_DATA_DIR"] = str(app_dir)
        with open(log_path, "w", encoding="utf-8") as log:
            app_proc = subprocess.Popen(
                [str(APP)], env=env, stdout=log, stderr=subprocess.STDOUT,
            )
        wait_for_port(app_port, app_proc)
        print(f"[ok] PastePigeon desktop app is listening on 127.0.0.1:{app_port}")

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

        deadline = time.time() + 5
        clip = ""
        while time.time() < deadline:
            clip = read_clipboard()
            if clip == payload:
                break
            time.sleep(0.15)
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
        print("WINDOWS APP SMOKE TEST PASSED")
        return 0
    except Exception as error:
        print(f"[fail] {error}")
        if log_path.exists():
            print("---- app.log ----")
            print(log_path.read_text(encoding="utf-8", errors="replace")[-3000:])
        return 1
    finally:
        if app_proc is not None and app_proc.poll() is None:
            app_proc.terminate()
            try:
                app_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                app_proc.kill()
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
