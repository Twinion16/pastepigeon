#!/usr/bin/env python3
"""End-to-end smoke test for the `pigeon` CLI node (real TCP + Noise XX + SAS).

Usage:
    cargo build -p pigeon-cli
    python scripts/e2e_smoke.py [path/to/pigeon]

Covers:
  * QR pairing URI parsing, SAS agreement and mutual trust persistence
  * bidirectional encrypted clipboard exchange (host <-> guest)
  * trusted reconnect without pairing (`pigeon send`)
  * sensitive-content blocking end to end
  * rejection of an untrusted device that knows the host key
  * LAN discovery probe/announce and `pigeon send --discover`
  * file transfer (`pigeon send-file`): multi-chunk file and zero-byte file,
    integrity verified by the receiver, saved under the requested folder
  * far-from-home addressing: `host --pair --advertise <hostname:port>`, pairing
    over a hostname, and trusted reconnect via hostname:port
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
    ROOT, "target", "debug", "pigeon.exe" if os.name == "nt" else "pigeon"
)
if not os.path.exists(EXE):
    sys.exit(f"pigeon binary not found at {EXE}; run `cargo build -p pigeon-cli` first")


def run(args, **kw):
    return subprocess.run([EXE, *args], capture_output=True, text=True, timeout=30, **kw)


SPAWNED = []


def spawn(args, **kw):
    """Start a host process and make sure it is reaped even if a check fails."""
    proc = subprocess.Popen(args, **kw)
    SPAWNED.append(proc)
    return proc


def free_udp_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def free_tcp_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for_line(proc, pattern, timeout=15):
    lines = []
    deadline = time.time() + timeout
    while time.time() < deadline:
        line = proc.stdout.readline()
        if not line:
            break
        lines.append(line.rstrip())
        m = re.search(pattern, line)
        if m:
            return m, lines
    raise AssertionError(f"pattern {pattern!r} not seen; output so far: {lines}")


def main():
    root = tempfile.mkdtemp(prefix="pigeon-e2e-")
    host_dir = os.path.join(root, "host")
    guest_dir = os.path.join(root, "guest")
    try:
        # 1. Pairing + bidirectional clipboard exchange.
        host = spawn(
            [EXE, "--data-dir", host_dir, "host", "--bind", "127.0.0.1:0", "--pair",
             "--yes", "--once", "--send", "hello from host PC"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        m, host_lines = wait_for_line(host, r"^PAIRING_URI=(\S+)")
        uri = m.group(1)
        guest = run(["--data-dir", guest_dir, "join", uri, "--yes",
                     "--send", "hello from guest phone", "--name", "Guest CLI"])
        host_out, _ = host.communicate(timeout=30)
        host_text = "\n".join(host_lines) + host_out

        assert guest.returncode == 0, guest.stdout + guest.stderr
        assert host.returncode == 0, host_text
        assert "hello from guest phone" in host_text
        assert "hello from host PC" in guest.stdout
        assert open(os.path.join(host_dir, "clipboard.txt"), encoding="utf-8").read() == "hello from guest phone"
        assert open(os.path.join(guest_dir, "clipboard.txt"), encoding="utf-8").read() == "hello from host PC"
        mh = re.search(r"sas=(\d{6})", host_text)
        mg = re.search(r"sas=(\d{6})", guest.stdout)
        assert mh and mg and mh.group(1) == mg.group(1), "SAS mismatch between host and guest"

        hid = re.search(r"device_id:\s+([0-9a-f]{32})", run(["--data-dir", host_dir, "info"]).stdout).group(1)
        gid = re.search(r"device_id:\s+([0-9a-f]{32})", run(["--data-dir", guest_dir, "info"]).stdout).group(1)
        assert gid in run(["--data-dir", host_dir, "devices"]).stdout
        assert hid in run(["--data-dir", guest_dir, "devices"]).stdout
        print(f"[ok] pairing + SAS {mh.group(1)} + encrypted exchange")

        # 2. Trusted reconnect without pairing token.
        host2 = spawn(
            [EXE, "--data-dir", host_dir, "host", "--bind", "127.0.0.1:0", "--once",
             "--send", "reply from host"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        m, h2_lines = wait_for_line(host2, r"LISTENING addr=(\S+)")
        addr = m.group(1)
        sent = run(["--data-dir", guest_dir, "send", addr, "--device", hid, "--text", "trusted hello"])
        h2_out, _ = host2.communicate(timeout=30)
        h2_text = "\n".join(h2_lines) + h2_out
        assert sent.returncode == 0, sent.stdout + sent.stderr
        assert host2.returncode == 0, h2_text
        assert "trusted hello" in h2_text and "reply from host" in sent.stdout
        assert open(os.path.join(host_dir, "clipboard.txt"), encoding="utf-8").read() == "trusted hello"
        assert open(os.path.join(guest_dir, "clipboard.txt"), encoding="utf-8").read() == "reply from host"
        print("[ok] trusted reconnect without pairing")

        # 3. Sensitive content is blocked end to end.
        host3 = spawn(
            [EXE, "--data-dir", host_dir, "host", "--bind", "127.0.0.1:0", "--once"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        m, h3_lines = wait_for_line(host3, r"LISTENING addr=(\S+)")
        sent3 = run(["--data-dir", guest_dir, "send", m.group(1), "--device", hid,
                     "--text", "password = hunter2"])
        h3_out, _ = host3.communicate(timeout=30)
        h3_text = "\n".join(h3_lines) + h3_out
        assert "blocked" in h3_text.lower() and "hunter2" not in h3_text
        assert "blocked_sensitive" in sent3.stdout
        assert open(os.path.join(host_dir, "clipboard.txt"), encoding="utf-8").read() == "trusted hello"
        print("[ok] sensitive content blocked on both devices")

        # 4. Untrusted device that knows the host key is rejected.
        stranger_dir = os.path.join(root, "stranger")
        run(["--data-dir", stranger_dir, "info"])
        shutil.copyfile(os.path.join(guest_dir, "trust.json"), os.path.join(stranger_dir, "trust.json"))
        host4 = spawn(
            [EXE, "--data-dir", host_dir, "host", "--bind", "127.0.0.1:0", "--once"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        m, h4_lines = wait_for_line(host4, r"LISTENING addr=(\S+)")
        bad = run(["--data-dir", stranger_dir, "send", m.group(1), "--device", hid,
                   "--text", "intrusion"])
        assert bad.returncode != 0 and "not_trusted" in (bad.stdout + bad.stderr), bad.stdout + bad.stderr
        host4.kill()
        h4_out, _ = host4.communicate(timeout=10)
        assert "REFUSED" in "\n".join(h4_lines) + (h4_out or "")
        assert open(os.path.join(host_dir, "clipboard.txt"), encoding="utf-8").read() == "trusted hello"
        print("[ok] untrusted device rejected (not_trusted)")

        # 5. LAN discovery: a trusted host answers UDP probes and send --discover works.
        discovery_port = free_udp_port()
        host5 = spawn(
            [EXE, "--data-dir", host_dir, "host", "--bind", "0.0.0.0:0",
             "--discover", "--discovery-port", str(discovery_port), "--once",
             "--send", "reply via discovery"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        _, h5_lines = wait_for_line(host5, r"LISTENING addr=0\.0\.0\.0:\d+")
        found = run(["--data-dir", guest_dir, "discover", "--discovery-port",
                     str(discovery_port), "--timeout", "2"])
        assert found.returncode == 0, found.stdout + found.stderr
        assert "DISCOVERED_COUNT=1" in found.stdout and hid in found.stdout, (
            found.stdout + found.stderr
        )
        sent5 = run(["--data-dir", guest_dir, "send", "--discover", "--device", hid,
                     "--text", "hello via discovery", "--discovery-port",
                     str(discovery_port), "--timeout", "3"])
        h5_out, _ = host5.communicate(timeout=30)
        h5_text = "\n".join(h5_lines) + h5_out
        assert sent5.returncode == 0, sent5.stdout + sent5.stderr
        assert "DISCOVERED device_id=" in sent5.stdout, sent5.stdout
        assert host5.returncode == 0, h5_text
        assert "hello via discovery" in h5_text, h5_text
        assert open(os.path.join(host_dir, "clipboard.txt"), encoding="utf-8").read() == "hello via discovery"
        assert open(os.path.join(guest_dir, "clipboard.txt"), encoding="utf-8").read() == "reply via discovery"
        print("[ok] LAN discovery: trusted host found and used without an address")

        # 6. File transfer over the encrypted session: a multi-chunk binary
        # file and a zero-byte file, received into --save-dir.
        recv_dir = os.path.join(root, "received")
        src_dir = os.path.join(root, "outbox")
        os.makedirs(src_dir, exist_ok=True)
        big_path = os.path.join(src_dir, "report.bin")
        big_data = os.urandom(48 * 1024 * 2 + 1234)
        with open(big_path, "wb") as f:
            f.write(big_data)
        empty_path = os.path.join(src_dir, "empty.txt")
        open(empty_path, "wb").close()

        host6 = spawn(
            [EXE, "--data-dir", host_dir, "host", "--bind", "127.0.0.1:0",
             "--max-sessions", "2", "--save-dir", recv_dir],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        m, h6_lines = wait_for_line(host6, r"LISTENING addr=(\S+)")
        addr6 = m.group(1)
        send_big = run(["--data-dir", guest_dir, "send-file", addr6, "--device", hid,
                        "--file", big_path])
        assert send_big.returncode == 0, send_big.stdout + send_big.stderr
        assert "FILE_ACCEPTED" in send_big.stdout, send_big.stdout
        assert "chunks=3" in send_big.stdout, send_big.stdout
        assert "FILE_RESULT" in send_big.stdout and "ok=true" in send_big.stdout, send_big.stdout
        assert "saved_name=report.bin" in send_big.stdout, send_big.stdout
        with open(os.path.join(recv_dir, "report.bin"), "rb") as f:
            assert f.read() == big_data, "received file content differs from the sent file"

        send_empty = run(["--data-dir", guest_dir, "send-file", addr6, "--device", hid,
                          "--file", empty_path])
        assert send_empty.returncode == 0, send_empty.stdout + send_empty.stderr
        assert "chunks=0" in send_empty.stdout, send_empty.stdout
        assert "ok=true" in send_empty.stdout and "saved_name=empty.txt" in send_empty.stdout, send_empty.stdout
        h6_out, _ = host6.communicate(timeout=30)
        h6_text = "\n".join(h6_lines) + h6_out
        assert host6.returncode == 0, h6_text
        assert "FILE_SAVED" in h6_text and "report.bin" in h6_text, h6_text
        assert os.path.getsize(os.path.join(recv_dir, "empty.txt")) == 0
        leftover = [n for n in os.listdir(recv_dir) if n.endswith(".part")]
        assert not leftover, f"temporary part files left behind: {leftover}"
        print("[ok] file transfer: multi-chunk + zero-byte files verified and saved")

        # 7. Far-from-home addressing: advertise a hostname in the pairing link,
        # pair over that hostname, then reconnect to it as a trusted device.
        far_host_dir = os.path.join(root, "far-host")
        far_guest_dir = os.path.join(root, "far-guest")
        port = free_tcp_port()
        advertised = f"LocalHost.:{port}"
        host7 = spawn(
            [EXE, "--data-dir", far_host_dir, "host", "--bind", f"127.0.0.1:{port}",
             "--pair", "--advertise", advertised, "--yes", "--once",
             "--send", "hello over a hostname"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        m, h7_lines = wait_for_line(host7, r"^PAIRING_URI=(\S+)")
        far_uri = m.group(1)
        assert f"host=localhost%3A{port}" in far_uri, far_uri
        joined7 = run(["--data-dir", far_guest_dir, "join", far_uri, "--yes",
                       "--send", "pairing via hostname"])
        h7_out, _ = host7.communicate(timeout=30)
        h7_text = "\n".join(h7_lines) + h7_out
        assert joined7.returncode == 0, joined7.stdout + joined7.stderr
        assert host7.returncode == 0, h7_text
        assert f"(localhost:{port})" in joined7.stdout, joined7.stdout
        assert "pairing via hostname" in h7_text, h7_text
        assert "hello over a hostname" in joined7.stdout, joined7.stdout
        far_hid = re.search(
            r"device_id:\s+([0-9a-f]{32})", run(["--data-dir", far_host_dir, "info"]).stdout
        ).group(1)

        host8 = spawn(
            [EXE, "--data-dir", far_host_dir, "host", "--bind", f"127.0.0.1:{port}",
             "--once", "--send", "reply over a hostname"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
        )
        wait_for_line(host8, r"LISTENING addr=")
        sent8 = run(["--data-dir", far_guest_dir, "send", f"localhost:{port}",
                     "--device", far_hid, "--text", "trusted via hostname"])
        h8_out, _ = host8.communicate(timeout=30)
        assert sent8.returncode == 0, sent8.stdout + sent8.stderr
        assert "trusted via hostname" in h8_out, h8_out
        assert "reply over a hostname" in sent8.stdout, sent8.stdout
        print("[ok] far-from-home: --advertise hostname pairing + trusted reconnect via hostname")

        bad7 = run(["--data-dir", far_host_dir, "host", "--bind", "127.0.0.1:0",
                    "--pair", "--advertise", "not a host"])
        assert bad7.returncode != 0 and "advertise" in (bad7.stdout + bad7.stderr).lower(), (
            bad7.stdout + bad7.stderr
        )
        bad8 = run(["--data-dir", far_host_dir, "host", "--bind", "127.0.0.1:0",
                    "--advertise", f"localhost:{port}"])
        assert bad8.returncode != 0 and "--pair" in (bad8.stdout + bad8.stderr), (
            bad8.stdout + bad8.stderr
        )
        print("[ok] far-from-home: invalid --advertise values are rejected")

        print("ALL E2E CHECKS PASSED")
    finally:
        for proc in SPAWNED:
            if proc.poll() is None:
                proc.kill()
                try:
                    proc.communicate(timeout=5)
                except Exception:
                    pass
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    main()
