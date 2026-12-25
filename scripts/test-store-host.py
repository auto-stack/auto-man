#!/usr/bin/env python3
"""PLAN-010 Auto Store host acceptance script.

Modes:
  fixture        Real host process checks for V-01/V-02 on any host: non-default
                 loopback port, Bearer header vs legacy GET, fragmented UTF-8
                 requests, query decoding, malformed boundaries, auth refusals
                 and occupied-port refusal. Credentials are ephemeral and are
                 never printed.
  stable-readonly
                 V-03 on Windows x64: isolated profile with only AutoPacs
                 catalog/stable-trust.json renamed to pacs-trust.json. Queries
                 and previews the official HTTPS catalog through both the host
                 and the Core CLI, compares the same snapshot and submits
                 nothing. Other hosts report the platform requirement instead
                 of fabricating a result.
  network-fault  V-04 interactive network contrast on Windows x64 through a
                 local CONNECT proxy: a stalled catalog request must not block
                 health, the failure is a structured error, and the same host
                 recovers once the proxy tunnels again.
  real-install   W-02 / V-05+V-06 on Windows x64: real host + Core CLI over a
                 signed local fixture index and independent ZIPs, two shared
                 IDs, duplicate/conflict/stale revision/interleaved/retry
                 tasks, launcher/file/inventory comparison, and PATH/real-root
                 unchanged snapshots.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import http.client
import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import zipfile
from pathlib import Path

INTERFACE = "auto.install/1"
DEFAULT_PORT = 17851
MAX_HEADER_BYTES = 16 * 1024
MAX_BODY_BYTES = 1024 * 1024


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def parse_raw_response(raw: bytes) -> tuple[int, dict]:
    head, _, body = raw.decode("utf-8", "replace").partition("\r\n\r\n")
    lines = head.splitlines()
    status = int(lines[0].split()[1]) if lines and len(lines[0].split()) > 1 else 0
    try:
        parsed = json.loads(body) if body else {}
    except json.JSONDecodeError:
        parsed = {"raw": body[:200]}
    return status, parsed


def http_call(port: int, method: str, target: str, headers: dict[str, str] | None = None, body: dict | None = None) -> tuple[int, dict, str]:
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
    raw_body = None
    request_headers = dict(headers or {})
    if body is not None:
        raw_body = json.dumps(body, separators=(",", ":")).encode("utf-8")
        request_headers["Content-Type"] = "application/json"
        request_headers["Content-Length"] = str(len(raw_body))
    conn.request(method, target, body=raw_body, headers=request_headers)
    response = conn.getresponse()
    payload = response.read()
    conn.close()
    try:
        parsed = json.loads(payload) if payload else {}
    except json.JSONDecodeError:
        parsed = {"raw": payload[:200].decode("utf-8", "replace")}
    return response.status, parsed, payload.decode("utf-8", "replace")


def raw_exchange(port: int, chunks: list[bytes], half_close: bool = False, read_timeout: float = 8.0) -> tuple[int, dict]:
    sock = socket.create_connection(("127.0.0.1", port), timeout=read_timeout)
    try:
        for chunk in chunks:
            sock.sendall(chunk)
            time.sleep(0.002)
        if half_close:
            sock.shutdown(socket.SHUT_WR)
        data = bytearray()
        while True:
            part = sock.recv(4096)
            if not part:
                break
            data.extend(part)
        return parse_raw_response(bytes(data))
    finally:
        sock.close()


def safe_assert(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def write_policy(state_dir: Path, tokens: dict[str, str]) -> Path:
    path = state_dir / "policy.json"
    path.write_text(
        json.dumps(
            {
                "entries": [
                    {"cred": tokens["owner"], "principal": "owner", "operations": ["search", "inventory", "plan", "submit", "task", "retry"]},
                    {"cred": tokens["readonly"], "principal": "readonly", "operations": ["search", "inventory", "task"]},
                    {"cred": tokens["retry_only"], "principal": "retry-only", "operations": ["retry"]},
                    {"cred": tokens["plan_only"], "principal": "plan-only", "operations": ["plan"]},
                ]
            },
            separators=(",", ":"),
        ),
        encoding="utf-8",
    )
    return path


def start_host(
    host: Path,
    state_dir: Path,
    port: int,
    log_path: Path,
    *,
    catalog: Path | None = None,
    provider: str | None = None,
    extra_env: dict[str, str] | None = None,
) -> subprocess.Popen:
    env = os.environ.copy()
    for name in (
        "AUTO_PACS_PREVIEW",
        "AUTO_INSTALL_PROVIDER",
        "AUTO_INSTALL_CATALOG",
        "AUTO_INSTALL_NIX_BIN",
        "AUTO_INSTALL_NIX_PROFILE",
        "AUTO_INSTALL_WINGET_ARP_FILE",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ):
        env.pop(name, None)
    for name in list(env):
        if name.startswith("FAKE_HOST_") or name.startswith("FAKE_WINGET_"):
            env.pop(name, None)
    env["AUTO_INSTALL_STATE_DIR"] = str(state_dir)
    env["AUTO_INSTALL_PORT"] = str(port)
    env["LOCALAPPDATA"] = str(state_dir / "localappdata")
    env["XDG_STATE_HOME"] = str(state_dir / "xdg-state")
    if catalog is not None:
        env["AUTO_INSTALL_CATALOG"] = str(catalog)
    if provider is not None:
        env["AUTO_INSTALL_PROVIDER"] = provider
    if extra_env:
        env.update(extra_env)
    log = log_path.open("wb")
    proc = subprocess.Popen(
        [str(host)],
        stdin=subprocess.DEVNULL,
        stdout=log,
        stderr=subprocess.STDOUT,
        env=env,
    )
    proc._plan010_log = log  # type: ignore[attr-defined]
    return proc


def host_log_text(log_path: Path) -> str:
    try:
        return log_path.read_text(encoding="utf-8", errors="replace")[-2000:]
    except OSError:
        return ""


def stop_host(proc: subprocess.Popen | None) -> None:
    if proc is None:
        return
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    log = getattr(proc, "_plan010_log", None)
    if log is not None:
        try:
            log.close()
        except OSError:
            pass


def wait_health(port: int, proc: subprocess.Popen, log_path: Path, timeout: float = 8.0) -> dict:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"host exited with {proc.returncode}: {host_log_text(log_path)}")
        try:
            status, body, _ = http_call(port, "GET", "/api/health")
            if status == 200 and body.get("interface") == INTERFACE and body.get("status") == "ok":
                return body
        except OSError:
            pass
        time.sleep(0.05)
    raise RuntimeError(f"host did not become healthy: {host_log_text(log_path)}")


def run_auto(auto: Path, state_dir: Path, args: list[str], env_extra: dict[str, str] | None = None, timeout: float = 40.0) -> dict:
    env = os.environ.copy()
    for name in (
        "AUTO_PACS_PREVIEW",
        "AUTO_INSTALL_PROVIDER",
        "AUTO_INSTALL_CATALOG",
        "AUTO_INSTALL_NIX_BIN",
        "AUTO_INSTALL_NIX_PROFILE",
        "AUTO_INSTALL_WINGET_ARP_FILE",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ):
        env.pop(name, None)
    env["AUTO_INSTALL_STATE_DIR"] = str(state_dir)
    env["LOCALAPPDATA"] = str(state_dir / "localappdata")
    env["XDG_STATE_HOME"] = str(state_dir / "xdg-state")
    if env_extra:
        env.update(env_extra)
    completed = subprocess.run(
        [str(auto), *args],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
        timeout=timeout,
    )
    stdout = completed.stdout.decode("utf-8", "replace")
    stderr = completed.stderr.decode("utf-8", "replace")
    if completed.returncode != 0:
        raise RuntimeError(f"auto {' '.join(args)} exited {completed.returncode}: {stderr[-800:] or stdout[-800:]}")
    try:
        return json.loads(stdout)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"auto {' '.join(args)} did not return JSON: {exc}: {stdout[-400:]}") from exc


def fixture_catalog(path: Path) -> None:
    items = []
    for item_id, title, keywords in (
        ("zh-note", "中文 编辑器", ["中文 编辑器", "editor"]),
        ("cpp-tool", "C++ Tool", ["C++"]),
    ):
        items.append(
            {
                "id": item_id,
                "title": title,
                "summary": f"{title} fixture",
                "keywords": keywords,
                "item_kind": "application",
                "mappings": [
                    {
                        "provider": "plan010-none",
                        "package_id": item_id,
                        "source": "fixture",
                        "scope": "user",
                        "platform": {"os": "plan010-none", "arch": "none"},
                        "support": {"install": True, "update": False, "uninstall": False},
                    }
                ],
            }
        )
    path.write_text(
        json.dumps({"schema": "auto-install-catalog/1", "revision": "fixture-v01", "items": items}),
        encoding="utf-8",
    )


def find_trust(explicit: str | None, anchors: list[Path]) -> Path:
    if explicit:
        candidate = Path(explicit).expanduser()
        safe_assert(candidate.is_file(), "the explicit trust file does not exist")
        return candidate
    if os.environ.get("AUTO_PACS_TRUST"):
        candidate = Path(os.environ["AUTO_PACS_TRUST"])
        safe_assert(candidate.is_file(), "AUTO_PACS_TRUST does not exist")
        return candidate
    checked = []
    for anchor in anchors:
        anchor = anchor.resolve()
        bases = [anchor, *anchor.parents]
        if anchor.is_file():
            bases = [anchor.parent, *anchor.parent.parents]
        for base in bases:
            for relative in ("auto-pacs/catalog/stable-trust.json", "../auto-pacs/catalog/stable-trust.json"):
                candidate = (base / relative).resolve()
                checked.append(candidate)
                if candidate.is_file():
                    return candidate
    raise RuntimeError(f"AutoPacs stable-trust.json not found (checked {checked[:6]}); pass AUTO_PACS_TRUST or --trust")


# ---------------------------------------------------------------------------
# Pure-Python Ed25519 signing for offline AutoPacs fixture indexes (RFC 8032).
# No third-party package is needed on the Windows acceptance host.
# ---------------------------------------------------------------------------

_ED_P = 2**255 - 19
_ED_L = 2**252 + 27742317777372353535851937790883648493
_ED_D = (-121665 * pow(121666, _ED_P - 2, _ED_P)) % _ED_P
_ED_I = pow(2, (_ED_P - 1) // 4, _ED_P)


def _ed_xrecover(y: int) -> int:
    xx = (y * y - 1) * pow(_ED_D * y * y + 1, _ED_P - 2, _ED_P) % _ED_P
    x = pow(xx, (_ED_P + 3) // 8, _ED_P)
    if (x * x - xx) % _ED_P != 0:
        x = (x * _ED_I) % _ED_P
    if x % 2 != 0:
        x = _ED_P - x
    return x


_ED_BY = 4 * pow(5, _ED_P - 2, _ED_P) % _ED_P
_ED_B = (_ed_xrecover(_ED_BY) % _ED_P, _ED_BY)


def _ed_add(p1: tuple[int, int], p2: tuple[int, int]) -> tuple[int, int]:
    x1, y1 = p1
    x2, y2 = p2
    denom_x = (1 + _ED_D * x1 * x2 * y1 * y2) % _ED_P
    denom_y = (1 - _ED_D * x1 * x2 * y1 * y2) % _ED_P
    x3 = (x1 * y2 + x2 * y1) * pow(denom_x, _ED_P - 2, _ED_P) % _ED_P
    y3 = (y1 * y2 + x1 * x2) * pow(denom_y, _ED_P - 2, _ED_P) % _ED_P
    return (x3, y3)


def _ed_mul(point: tuple[int, int], scalar: int) -> tuple[int, int]:
    if scalar == 0:
        return (0, 1)
    half = _ed_mul(point, scalar // 2)
    out = _ed_add(half, half)
    if scalar & 1:
        out = _ed_add(out, point)
    return out


def _ed_encode(point: tuple[int, int]) -> bytes:
    x, y = point
    return int.to_bytes(y | ((x & 1) << 255), 32, "little")


def _ed_secret_expand(seed: bytes) -> tuple[int, bytes]:
    digest = hashlib.sha512(seed).digest()
    scalar = int.from_bytes(digest[:32], "little")
    scalar &= (1 << 254) - 8
    scalar |= 1 << 254
    return scalar, digest[32:]


def ed25519_public_key(seed: bytes) -> bytes:
    scalar, _ = _ed_secret_expand(seed)
    return _ed_encode(_ed_mul(_ED_B, scalar))


def ed25519_sign(seed: bytes, message: bytes) -> bytes:
    scalar, prefix = _ed_secret_expand(seed)
    nonce = int.from_bytes(hashlib.sha512(prefix + message).digest(), "little") % _ED_L
    point = _ed_mul(_ED_B, nonce)
    challenge = int.from_bytes(
        hashlib.sha512(_ed_encode(point) + ed25519_public_key(seed) + message).digest(),
        "little",
    ) % _ED_L
    signature = (nonce + challenge * scalar) % _ED_L
    return _ed_encode(point) + int.to_bytes(signature, 32, "little")


_FIXTURE_KEY_ID = "plan010-real-install-key"
_FIXTURE_SEED = bytes([77] * 32)
_TEST_COMMIT = "0123456789abcdef0123456789abcdef01234567"


def _zip_bytes(filename: str, data: bytes) -> None:
    path = Path(filename)
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_STORED) as archive:
        for relative, body in data:
            info = zipfile.ZipInfo(relative)
            info.create_system = 0
            info.external_attr = 0
            archive.writestr(info, body)


def build_fixture_artifact(archives: Path, exe_bytes: bytes, artifact_id: str, version: str, *, bad_manifest: bool = False) -> dict:
    exe_sha = hashlib.sha256(exe_bytes).hexdigest()
    manifest = {
        "app": artifact_id,
        "version": version,
        "source_revision": _TEST_COMMIT,
        "files": [
            {
                "path": f"{artifact_id}.exe",
                "bytes": len(exe_bytes),
                "sha256": "0" * 64 if bad_manifest else exe_sha,
            }
        ],
    }
    manifest_bytes = json.dumps(manifest, separators=(",", ":")).encode("utf-8")
    filename = f"{artifact_id}-{version}.zip"
    zip_path = archives / filename
    _zip_bytes(
        str(zip_path),
        [
            (f"payload/{artifact_id}.exe", exe_bytes),
            ("payload/resources/release-manifest.json", manifest_bytes),
        ],
    )
    zip_bytes = zip_path.read_bytes()
    return {
        "id": artifact_id,
        "title": artifact_id,
        "summary": f"PLAN-010 {artifact_id} fixture",
        "version": version,
        "os": "windows",
        "arch": "x86_64",
        "source_commit": _TEST_COMMIT,
        "url": f"https://github.com/auto-stack/{artifact_id}/releases/download/v{version}/{filename}",
        "bytes": len(zip_bytes),
        "sha256": hashlib.sha256(zip_bytes).hexdigest(),
        "archive": "zip",
        "manifest_path": "payload/resources/release-manifest.json",
        "entrypoint": f"payload/{artifact_id}.exe",
        "runtime_requirements": [],
    }


def write_fixture_index(index_path: Path, sequence: int, artifacts: list[dict]) -> None:
    payload = json.dumps(
        {
            "schema": "auto-pacs-index/1",
            "channel": "stable",
            "sequence": sequence,
            "expires_at": "2030-01-01T00:00:00Z",
            "artifacts": artifacts,
        },
        separators=(",", ":"),
    ).encode("utf-8")
    envelope = {
        "schema": "auto-pacs-index-envelope/1",
        "key_id": _FIXTURE_KEY_ID,
        "payload_b64": base64.b64encode(payload).decode("ascii"),
        "signature_b64": base64.b64encode(ed25519_sign(_FIXTURE_SEED, payload)).decode("ascii"),
    }
    index_path.write_text(json.dumps(envelope, separators=(",", ":")), encoding="utf-8")


def _app_tree(app_dir: Path) -> dict[str, str]:
    if not app_dir.is_dir():
        return {}
    out = {}
    for path in sorted(app_dir.rglob("*")):
        if path.is_file():
            out[str(path.relative_to(app_dir)).replace("\\", "/")] = hashlib.sha256(path.read_bytes()).hexdigest()
    return out


def _path_snapshot() -> dict:
    try:
        import winreg  # type: ignore

        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Environment") as key:
            value, _kind = winreg.QueryValueEx(key, "Path")
        return {"available": True, "path": value}
    except Exception as exc:
        return {"available": False, "error": str(exc)}


def _dir_snapshot(root: Path, max_depth: int = 2) -> list:
    if not root.exists():
        return []
    root_depth = len(root.parts)
    out = []
    for path in sorted(root.rglob("*")):
        if len(path.parts) - root_depth > max_depth:
            continue
        try:
            stat = path.stat()
        except OSError:
            continue
        out.append([str(path.relative_to(root)), path.is_dir(), stat.st_size, stat.st_mtime_ns])
    return out


def mode_fixture(args: argparse.Namespace) -> dict:
    host = Path(args.host).resolve()
    safe_assert(host.is_file(), "host binary does not exist")
    tokens = {
        "owner": secrets.token_hex(16),
        "readonly": secrets.token_hex(16),
        "retry_only": secrets.token_hex(16),
        "plan_only": secrets.token_hex(16),
    }
    checked: list[str] = []
    proc = None
    with tempfile.TemporaryDirectory(prefix="plan010-fixture-") as tmp:
        root = Path(tmp)
        state = root / "state"
        state.mkdir()
        catalog = root / "catalog.json"
        fixture_catalog(catalog)
        write_policy(state, tokens)
        port = free_port()
        while port == DEFAULT_PORT:
            port = free_port()
        log_path = root / "host.log"
        proc = start_host(host, state, port, log_path, catalog=catalog, provider="__plan010_none__")
        try:
            health = wait_health(port, proc, log_path)
            safe_assert(health.get("schema_version") == 1, "health schema_version")
            checked.append("V-01 health and non-default port")

            auth = {"Authorization": f"Bearer {tokens['owner']}"}
            status, body, _ = http_call(port, "GET", "/api/catalog?interface_version=auto.install%2F1&q=%E4%B8%AD%E6%96%87+%E7%BC%96%E8%BE%91%E5%99%A8", headers=auth)
            safe_assert(status == 200 and body.get("query") == "中文 编辑器", f"Bearer query failed: {status}")
            safe_assert(any(entry.get("id") == "zh-note" for entry in body.get("entries", [])), "zh-note missing")
            status, body, _ = http_call(port, "GET", f"/api/catalog?interface_version=auto.install/1&cred={tokens['owner']}&q=")
            safe_assert(status == 200, f"legacy cred GET failed: {status} {body.get('code')}")
            checked.append("V-01 Bearer header and legacy cred GET")

            status, body, _ = http_call(port, "GET", f"/api/catalog?interface_version=auto.install%2F1&cred={tokens['readonly']}", headers=auth)
            safe_assert(status == 400, "conflicting credential sources must be refused")
            status, body, _ = http_call(port, "GET", "/api/catalog?interface_version=auto.install%2F99&q=", headers=auth)
            safe_assert(status == 400, "wrong interface version must be refused")
            status, body, _ = http_call(port, "GET", "/api/catalog?interface_version=auto.install%2F1&q=", headers={"Authorization": "Bearer not-a-real-token"})
            safe_assert(status == 403, "unknown credential must be refused")
            checked.append("V-01 identity conflicts and bad version")

            request = (
                "GET /api/catalog?interface_version=auto.install%2F1&q=中文+编辑器 HTTP/1.1\r\n"
                "Host: 127.0.0.1\r\n"
                f"Authorization: Bearer {tokens['owner']}\r\n\r\n"
            ).encode("utf-8")
            chinese_at = request.index("中".encode("utf-8"))
            head_end = request.index(b"\r\n\r\n") + 4
            chunks = [request[:13], request[13:chinese_at + 1], request[chinese_at + 1:head_end], request[head_end:]]
            status, body = raw_exchange(port, chunks)
            safe_assert(status == 200 and body.get("query") == "中文 编辑器", "fragmented UTF-8 GET failed")
            checked.append("V-02 fragmented UTF-8 request")

            for suffix, expected_query, expected_id in (
                ("q=C%2B%2B", "C++", "cpp-tool"),
                ("q=C%20%2B%2B", "C ++", "cpp-tool"),
                ("q=%E4%B8%AD%E6%96%87%20%E7%BC%96%E8%BE%91%E5%99%A8", "中文 编辑器", "zh-note"),
                ("q=%E4%B8%8D%E5%AD%98%E5%9C%A8", "不存在", None),
            ):
                status, body, _ = http_call(port, "GET", f"/api/catalog?interface_version=auto.install%2F1&{suffix}", headers=auth)
                safe_assert(status == 200 and body.get("query") == expected_query, f"query decode failed for {suffix}")
                ids = [entry.get("id") for entry in body.get("entries", [])]
                safe_assert((expected_id in ids) if expected_id else not ids, f"query result mismatch for {suffix}")
            checked.append("V-02 query form decoding and zero match")

            body_json = json.dumps(
                {"interface_version": INTERFACE, "cred": tokens["owner"], "id": "不存在", "op": "install", "scope": "user"},
                ensure_ascii=False,
                separators=(",", ":"),
            ).encode("utf-8")
            post = (
                b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n"
                + f"Content-Length: {len(body_json)}\r\nConnection: close\r\n\r\n".encode()
                + body_json
            )
            prefix = len(post) - len(body_json)
            chinese_at = post.index("不存在".encode("utf-8"))
            status, parsed = raw_exchange(port, [post[:prefix + 7], post[prefix + 7:chinese_at + 1], post[chinese_at + 1:]])
            safe_assert(status == 404 and parsed.get("code") == "unknown_id", "fragmented JSON body failed")
            checked.append("V-02 fragmented JSON body")

            status, parsed = raw_exchange(port, [b"GET /api/catalog?interface_version=auto.install/1&cred=" + tokens["owner"].encode() + b"&q=%FF HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"])
            safe_assert(status == 400, "invalid UTF-8 query must be refused")
            status, parsed = raw_exchange(port, [b"GET /api/catalog?interface_version=auto.install/1&cred=" + tokens["owner"].encode() + b"&q=%ZZ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"])
            safe_assert(status == 400, "invalid percent escape must be refused")
            status, parsed = raw_exchange(port, [b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"i"], half_close=True)
            safe_assert(status == 400, "truncated body must be refused")
            status, parsed = raw_exchange(port, [b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\n"])
            safe_assert(status == 400, "truncated headers must be refused")
            status, parsed = raw_exchange(port, [b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\nabc"])
            safe_assert(status == 400, "body longer than Content-Length must be refused")
            status, parsed = raw_exchange(port, [b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\xff\xfe"])
            safe_assert(status == 400, "invalid UTF-8 body must be refused")
            status, parsed = raw_exchange(port, [f"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {MAX_BODY_BYTES + 1}\r\nConnection: close\r\n\r\n".encode()])
            safe_assert(status == 400, "over-boundary body must be refused")
            status, parsed = raw_exchange(port, [f"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pad: {'a' * MAX_HEADER_BYTES}\r\n\r\n".encode()])
            safe_assert(status == 400, "over-boundary headers must be refused")
            checked.append("V-02 truncation, length and encoding boundaries")

            padded = json.dumps(
                {"interface_version": INTERFACE, "cred": tokens["owner"], "id": "不存在", "op": "install", "scope": "user"},
                separators=(",", ":"),
            ).encode("utf-8")
            padded += b" " * (MAX_BODY_BYTES - len(padded))
            over_body = (
                b"POST /api/plan HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n"
                + f"Content-Length: {len(padded)}\r\nConnection: close\r\n\r\n".encode()
                + padded
            )
            status, parsed = raw_exchange(port, [over_body], read_timeout=10.0)
            safe_assert(status == 404 and parsed.get("code") == "unknown_id", "boundary-sized body did not reach dispatch")
            checked.append("V-02 boundary-sized body accepted")

            for cred, path, body in (
                (tokens["readonly"], "/api/plan", {"interface_version": INTERFACE, "cred": tokens["readonly"], "id": "zh-note", "op": "install", "scope": "user"}),
                (tokens["retry_only"], "/api/retry", {"interface_version": INTERFACE, "cred": tokens["retry_only"], "task_id": "job_missing"}),
                (tokens["plan_only"], "/api/retry", {"interface_version": INTERFACE, "cred": tokens["plan_only"], "task_id": "job_missing"}),
            ):
                status, parsed, _ = http_call(port, "POST", path, body=body)
                safe_assert(status == 403, f"unauthorized {path} must be refused: {status}")
            status, tasks, _ = http_call(port, "GET", "/api/tasks?interface_version=auto.install%2F1", headers=auth)
            safe_assert(status == 200 and tasks.get("tasks") == [], "unauthorized calls created tasks")
            status, tasks, _ = http_call(port, "GET", "/api/tasks?interface_version=auto.install%2F1", headers=auth)
            safe_assert(status == 200 and tasks.get("tasks") == [], "malformed or refused requests created tasks")
            checked.append("V-02 authorization refusals leave no task")

            # Occupied port: host exits with bind failure; the listener sees no connection.
            occupied = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            occupied.bind(("127.0.0.1", 0))
            occupied.listen(1)
            occupied_port = int(occupied.getsockname()[1])
            occupying_log = root / "occupied.log"
            challenger = start_host(host, state, occupied_port, occupying_log, catalog=catalog, provider="__plan010_none__")
            try:
                deadline = time.time() + 5
                while challenger.poll() is None and time.time() < deadline:
                    time.sleep(0.02)
                safe_assert(challenger.poll() is not None and challenger.returncode != 0, "host must fail on an occupied port")
                occupied.settimeout(0.2)
                try:
                    conn, _ = occupied.accept()
                except socket.timeout:
                    conn = None
                safe_assert(conn is None, "occupied listener received a connection")
            finally:
                if challenger.poll() is None:
                    stop_host(challenger)
                occupied.close()
            checked.append("V-01 occupied port fails closed without credentials")

            bad_env = os.environ.copy()
            for name in (
                "AUTO_PACS_PREVIEW",
                "AUTO_INSTALL_PROVIDER",
                "AUTO_INSTALL_CATALOG",
                "AUTO_INSTALL_NIX_BIN",
                "AUTO_INSTALL_NIX_PROFILE",
                "AUTO_INSTALL_WINGET_ARP_FILE",
            ):
                bad_env.pop(name, None)
            bad_env.update(
                {
                    "AUTO_INSTALL_PORT": "not-a-port",
                    "AUTO_INSTALL_STATE_DIR": str(state),
                    "AUTO_INSTALL_CATALOG": str(catalog),
                    "AUTO_INSTALL_POLICY": str(state / "policy.json"),
                }
            )
            bad = subprocess.run([str(host)], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=bad_env, timeout=5)
            safe_assert(bad.returncode != 0 and b"AUTO_INSTALL_PORT" in bad.stdout, "invalid AUTO_INSTALL_PORT must fail closed")
            checked.append("V-01 invalid port override fails closed")
        finally:
            stop_host(proc)

    return {
        "mode": "fixture",
        "host": str(host),
        "port": port,
        "checks": checked,
    }


def _require_windows(mode: str) -> None:
    if sys.platform != "win32":
        raise RuntimeError(
            f"{mode} requires Windows x64; this host is {sys.platform}. The Linux/ARM64 fixture mode passes, but real AutoPacs catalog calls run only in the Windows x64 acceptance environment."
        )


def compare_online_snapshot(args: argparse.Namespace, port: int, state: Path, tokens: dict, host_proc: subprocess.Popen, host_log: Path, auto: Path) -> tuple[dict, dict, str, list[str]]:
    auth = {"Authorization": f"Bearer {tokens['owner']}"}
    last_error = None
    skipped: list[str] = []
    for attempt in range(1, 4):
        chosen = None
        cli_catalog = cli_plan = host_catalog = host_plan = None
        # Prefer AutoScape; fall back to another available official ID when the
        # isolated profile lacks a declared runtime (e.g. WebView2 on Server Core).
        for item_id in ("auto-scape", "auto-edit"):
            try:
                candidate_catalog = run_auto(auto, state, ["install", "catalog", item_id])
                candidate_plan = run_auto(
                    auto, state, ["install", "plan", "--op", "install", "--id", item_id, "--scope", "user"]
                )
            except RuntimeError as exc:
                if "provider_unavailable" in str(exc) and "required runtime unavailable" in str(exc):
                    skipped.append(item_id)
                    continue
                raise
            status, candidate_host_catalog, _ = http_call(
                port,
                "GET",
                f"/api/catalog?interface_version=auto.install%2F1&q={item_id}",
                headers=auth,
            )
            safe_assert(status == 200, f"host catalog returned {status}")
            plan_body = {"interface_version": INTERFACE, "cred": tokens["owner"], "id": item_id, "op": "install", "scope": "user"}
            status, candidate_host_plan, _ = http_call(port, "POST", "/api/plan", headers=auth, body=plan_body)
            if status != 200:
                if (
                    status == 500
                    and candidate_host_plan.get("code") == "provider_unavailable"
                    and "required runtime unavailable" in str(candidate_host_plan.get("message"))
                ):
                    skipped.append(item_id)
                    continue
                raise AssertionError(f"host plan {item_id} returned {status}: {candidate_host_plan}")
            chosen = item_id
            cli_catalog, cli_plan, host_catalog, host_plan = (
                candidate_catalog,
                candidate_plan,
                candidate_host_catalog,
                candidate_host_plan,
            )
            break
        safe_assert(chosen is not None, f"no previewable available official ID; skipped={skipped}")
        if (
            cli_catalog.get("catalog_revision") != host_catalog.get("catalog_revision")
            or cli_plan.get("catalog_revision") != cli_catalog.get("catalog_revision")
            or host_plan.get("catalog_revision") != host_catalog.get("catalog_revision")
        ):
            last_error = "snapshot changed during comparison; retrying the same revision"
            continue
        safe_assert(host_proc.poll() is None, f"host exited after online requests: {host_log_text(host_log)}")

        host_entries = {entry.get("id"): entry for entry in host_catalog.get("entries", [])}
        cli_entries = {entry.get("id"): entry for entry in cli_catalog.get("entries", [])}
        safe_assert(chosen in host_entries and chosen in cli_entries, f"{chosen} missing from catalog")
        for field in ("title", "summary", "item_kind", "availability", "mapping", "installed", "actions", "reason"):
            safe_assert(
                host_entries[chosen].get(field) == cli_entries[chosen].get(field),
                f"catalog entry field mismatch: {field}",
            )
        for field in (
            "id",
            "op",
            "title",
            "target",
            "target_version",
            "current_version",
            "catalog_revision",
            "estimated_download_bytes",
            "requires_elevation",
            "install_path",
            "mapping",
            "state_token",
        ):
            safe_assert(
                host_plan.get(field) == cli_plan.get(field),
                f"plan field mismatch: {field}",
            )
        safe_assert(host_plan.get("plan_id") != cli_plan.get("plan_id"), "each preview must be unique")
        safe_assert(host_plan["target"]["provider"] == "auto-pacs", "unexpected provider")
        safe_assert("install" in host_entries[chosen]["actions"], "install action missing")
        safe_assert(host_entries[chosen].get("installed") is None, "preview must not install")

        status, host_tasks, _ = http_call(port, "GET", "/api/tasks?interface_version=auto.install%2F1", headers=auth)
        safe_assert(status == 200 and host_tasks.get("tasks") == [], "online read-only check created a task")
        cli_tasks = run_auto(auto, state, ["install", "tasks"])
        safe_assert(cli_tasks.get("tasks") == [], "CLI online read-only check created a task")
        return host_catalog, host_plan, chosen, skipped
    raise RuntimeError(f"official snapshot did not stay stable across three attempts: {last_error}")

def mode_stable_readonly(args: argparse.Namespace) -> dict:
    _require_windows("stable-readonly")
    host = Path(args.host).resolve()
    auto = Path(args.auto).resolve()
    safe_assert(host.is_file() and auto.is_file(), "host/auto binaries must exist")
    trust_source = find_trust(args.trust, [Path.cwd(), host, auto])
    tokens = {"owner": secrets.token_hex(16), "readonly": secrets.token_hex(16), "retry_only": secrets.token_hex(16), "plan_only": secrets.token_hex(16)}
    checked: list[str] = []
    proc = None
    with tempfile.TemporaryDirectory(prefix="plan010-online-") as tmp:
        root = Path(tmp)
        state = root / "state"
        state.mkdir()
        shutil.copyfile(trust_source, state / "pacs-trust.json")
        write_policy(state, tokens)
        port = free_port()
        while port == DEFAULT_PORT:
            port = free_port()
        log_path = root / "host.log"
        proc = start_host(host, state, port, log_path, catalog=None, provider=None)
        try:
            wait_health(port, proc, log_path)
            host_catalog, host_plan, chosen_id, skipped = compare_online_snapshot(
                args, port, state, tokens, proc, log_path, auto
            )
            checked.append("V-03 host and CLI query the official stable catalog")
            checked.append(f"V-03 host and CLI preview the same {chosen_id} snapshot without submitting")
            return {
                "mode": "stable-readonly",
                "host": str(host),
                "auto": str(auto),
                "trust_source": str(trust_source),
                "catalog_revision": host_catalog.get("catalog_revision"),
                "snapshot_sequence": host_catalog.get("catalog_revision"),
                "chosen_id": chosen_id,
                "skipped_candidates": skipped,
                "plan": {
                    "id": host_plan.get("id"),
                    "target": host_plan.get("target"),
                    "target_version": host_plan.get("target_version"),
                    "estimated_download_bytes": host_plan.get("estimated_download_bytes"),
                    "install_path": host_plan.get("install_path"),
                    "requires_elevation": host_plan.get("requires_elevation"),
                },
                "checks": checked,
            }
        finally:
            stop_host(proc)


class FaultProxy:
    """A local CONNECT proxy with selectable stall/failure/tunnel behavior."""

    def __init__(self) -> None:
        self.server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.server.bind(("127.0.0.1", 0))
        self.server.listen(16)
        self.port = int(self.server.getsockname()[1])
        self.mode = "stall"
        self.lock = threading.Lock()
        self.stalled: list[socket.socket] = []
        self.release = threading.Event()
        self.stop = threading.Event()
        self.threads: list[threading.Thread] = []
        self.thread = threading.Thread(target=self._accept_loop, daemon=True)
        self.thread.start()

    def set_mode(self, mode: str) -> None:
        self.mode = mode
        if mode != "stall":
            self.release.set()
            with self.lock:
                stalled, self.stalled = self.stalled, []
            for sock in stalled:
                try:
                    sock.close()
                except OSError:
                    pass
            if mode == "tunnel":
                self.release.clear()

    def stalled_count(self) -> int:
        with self.lock:
            return len(self.stalled)

    def _accept_loop(self) -> None:
        while not self.stop.is_set():
            try:
                conn, _ = self.server.accept()
            except OSError:
                return
            worker = threading.Thread(target=self._handle, args=(conn,), daemon=True)
            worker.start()
            self.threads.append(worker)

    def _handle(self, conn: socket.socket) -> None:
        try:
            conn.settimeout(5)
            buff = b""
            while b"\r\n\r\n" not in buff and len(buff) < MAX_HEADER_BYTES:
                part = conn.recv(4096)
                if not part:
                    return
                buff += part
            first = buff.split(b"\r\n", 1)[0].decode("ascii", "replace")
            if not first.upper().startswith("CONNECT "):
                conn.sendall(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                return
            target = first.split()[1]
            host_name, _, port_text = target.rpartition(":")
            mode = self.mode
            if mode == "stall":
                with self.lock:
                    self.stalled.append(conn)
                self.release.wait(timeout=8)
                if self.mode != "stall":
                    return
                conn.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                return
            upstream = socket.create_connection((host_name, int(port_text)), timeout=8)
            try:
                conn.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                conn.settimeout(None)
                upstream.settimeout(None)

                def pump(source: socket.socket, destination: socket.socket) -> None:
                    try:
                        while True:
                            data = source.recv(65536)
                            if not data:
                                break
                            destination.sendall(data)
                    except OSError:
                        pass
                    finally:
                        try:
                            destination.shutdown(socket.SHUT_WR)
                        except OSError:
                            pass

                t1 = threading.Thread(target=pump, args=(conn, upstream), daemon=True)
                t2 = threading.Thread(target=pump, args=(upstream, conn), daemon=True)
                t1.start()
                t2.start()
                t1.join(timeout=20)
                t2.join(timeout=20)
            finally:
                upstream.close()
        except OSError:
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    def close(self) -> None:
        self.stop.set()
        self.release.set()
        try:
            self.server.close()
        except OSError:
            pass
        with self.lock:
            stalled, self.stalled = self.stalled, []
        for sock in stalled:
            try:
                sock.close()
            except OSError:
                pass


def mode_network_fault(args: argparse.Namespace) -> dict:
    _require_windows("network-fault")
    host = Path(args.host).resolve()
    auto = Path(args.auto).resolve()
    safe_assert(host.is_file() and auto.is_file(), "host/auto binaries must exist")
    trust_source = find_trust(args.trust, [Path.cwd(), host, auto])
    tokens = {"owner": secrets.token_hex(16), "readonly": secrets.token_hex(16), "retry_only": secrets.token_hex(16), "plan_only": secrets.token_hex(16)}
    proxy = FaultProxy()
    proc = None
    checked: list[str] = []
    with tempfile.TemporaryDirectory(prefix="plan010-fault-") as tmp:
        root = Path(tmp)
        state = root / "state"
        state.mkdir()
        shutil.copyfile(trust_source, state / "pacs-trust.json")
        write_policy(state, tokens)
        port = free_port()
        while port == DEFAULT_PORT:
            port = free_port()
        log_path = root / "host.log"
        proc = start_host(
            host,
            state,
            port,
            log_path,
            catalog=None,
            provider=None,
            extra_env={"HTTPS_PROXY": f"http://127.0.0.1:{proxy.port}", "https_proxy": f"http://127.0.0.1:{proxy.port}"},
        )
        try:
            wait_health(port, proc, log_path)
            auth = {"Authorization": f"Bearer {tokens['owner']}"}
            results: dict[str, dict] = {}

            def slow_catalog() -> None:
                try:
                    status, body, raw = http_call(
                        port,
                        "GET",
                        "/api/catalog?interface_version=auto.install%2F1&q=auto-scape",
                        headers=auth,
                    )
                    results["slow"] = {"status": status, "code": body.get("code"), "message": body.get("message")}
                except Exception as exc:  # keep the thread result visible to the main assertion
                    results["slow"] = {"error": str(exc)}

            worker = threading.Thread(target=slow_catalog, daemon=True)
            worker.start()
            deadline = time.time() + 8
            while proxy.stalled_count() == 0 and time.time() < deadline:
                time.sleep(0.02)
            safe_assert(proxy.stalled_count() > 0, "slow catalog request did not reach the proxy")

            health_started = time.time()
            status, health, _ = http_call(port, "GET", "/api/health")
            health_elapsed = time.time() - health_started
            safe_assert(status == 200 and health.get("status") == "ok", "health failed during slow catalog request")
            safe_assert(health_elapsed < 1.0, f"health waited behind the slow catalog request: {health_elapsed:.3f}s")
            checked.append("V-04 health answers while a slow catalog request is in flight")

            proxy.set_mode("fail")
            worker.join(timeout=10)
            slow = results.get("slow", {})
            safe_assert(
                slow.get("status") not in (None, 200) and slow.get("code") in {"provider_unavailable", "read_failed"},
                f"catalog network failure was not a structured error: {slow}",
            )
            safe_assert(proc.poll() is None, f"host panicked or exited after catalog failure: {host_log_text(log_path)}")
            checked.append("V-04 catalog failure returns a structured error and the host stays alive")

            proxy.set_mode("tunnel")
            status, body, _ = http_call(
                port,
                "GET",
                "/api/catalog?interface_version=auto.install%2F1&q=auto-scape",
                headers=auth,
            )
            safe_assert(status == 200 and "pacs-stable" in str(body.get("catalog_revision", "")), "host did not recover after fault cleared")
            checked.append("V-04 same host succeeds after the network fault clears")

            status, tasks, _ = http_call(port, "GET", "/api/tasks?interface_version=auto.install%2F1", headers=auth)
            safe_assert(status == 200 and tasks.get("tasks") == [], "network check created a task")
            cli_catalog = run_auto(auto, state, ["install", "catalog", "auto-scape"], env_extra={"HTTPS_PROXY": f"http://127.0.0.1:{proxy.port}", "https_proxy": f"http://127.0.0.1:{proxy.port}"})
            safe_assert(cli_catalog.get("catalog_revision"), "CLI could not read the restored catalog")
            checked.append("V-04 CLI reads the restored catalog through the same proxy")
            return {
                "mode": "network-fault",
                "host": str(host),
                "auto": str(auto),
                "proxy_port": proxy.port,
                "health_elapsed_s": round(health_elapsed, 4),
                "failure": slow,
                "recovered_revision": body.get("catalog_revision"),
                "checks": checked,
            }
        finally:
            stop_host(proc)
            proxy.close()


def mode_real_install(args: argparse.Namespace) -> dict:
    """W-02 (Windows x64): real host + Core CLI with signed fixture ZIPs."""
    _require_windows("real-install")
    host = Path(args.host).resolve()
    auto = Path(args.auto).resolve()
    safe_assert(host.is_file() and auto.is_file(), "host/auto binaries must exist")
    whoami = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32" / "whoami.exe"
    safe_assert(whoami.is_file(), "System32\\whoami.exe is required for the fixture entrypoint")
    exe_bytes = whoami.read_bytes()
    real_localappdata = Path(os.environ.get("LOCALAPPDATA", ""))
    real_auto_root = real_localappdata / "auto"
    path_before = _path_snapshot()
    real_root_before = _dir_snapshot(real_auto_root)
    tokens = {"owner": secrets.token_hex(16), "readonly": secrets.token_hex(16), "retry_only": secrets.token_hex(16), "plan_only": secrets.token_hex(16)}
    checked: list[str] = []
    proc = None
    with tempfile.TemporaryDirectory(prefix="plan010-real-") as tmp:
        root = Path(tmp)
        state = root / "state"
        state.mkdir()
        localappdata = root / "localappdata"
        localappdata.mkdir()
        root_env = localappdata / "auto"
        archives = root / "archives"
        archives.mkdir()
        index_path = root / "index.json"
        artifacts = [
            build_fixture_artifact(archives, exe_bytes, "auto-scape", "0.1.0"),
            build_fixture_artifact(archives, exe_bytes, "auto-edit", "0.5.1"),
            build_fixture_artifact(archives, exe_bytes, "p010-dup", "1.0.0"),
            build_fixture_artifact(archives, exe_bytes, "p010-new", "1.0.0"),
            build_fixture_artifact(archives, exe_bytes, "p010-retry", "0.1.0", bad_manifest=True),
        ]
        write_fixture_index(index_path, 1, artifacts)
        (state / "pacs-trust.json").write_text(
            json.dumps(
                {
                    "key_id": _FIXTURE_KEY_ID,
                    "public_key_b64": base64.b64encode(ed25519_public_key(_FIXTURE_SEED)).decode("ascii"),
                    "fixture_index": str(index_path),
                    "fixture_archives": str(archives),
                }
            ),
            encoding="utf-8",
        )
        write_policy(state, tokens)
        port = free_port()
        while port == DEFAULT_PORT:
            port = free_port()
        log_path = root / "host.log"
        proc = start_host(host, state, port, log_path, catalog=None, provider=None, extra_env={"LOCALAPPDATA": str(localappdata)})
        try:
            wait_health(port, proc, log_path)
            auth = {"Authorization": f"Bearer {tokens['owner']}"}
            post = lambda path, body: http_call(port, "POST", path, headers=auth, body=body)  # noqa: E731
            get = lambda path: http_call(port, "GET", path, headers=auth)  # noqa: E731
            cli_env = {
                "LOCALAPPDATA": str(localappdata),
                "AUTO_INSTALL_POLICY": str(state / "policy.json"),
            }

            def host_task(task_id: str, terminal: set[str] | None = None, timeout: float = 12.0) -> dict:
                terminal = terminal or {"succeeded", "failed", "interrupted"}
                deadline = time.time() + timeout
                while time.time() < deadline:
                    status, task, _ = get(f"/api/tasks/{task_id}?interface_version=auto.install%2F1")
                    safe_assert(status == 200, f"host task read failed: {status}")
                    if task.get("state") in terminal:
                        return task
                    time.sleep(0.05)
                raise TimeoutError(f"host task {task_id} did not settle; log: {host_log_text(log_path)}")

            def submit_plan(plan: dict, key: str | None) -> tuple[int, dict]:
                body = {
                    "interface_version": INTERFACE,
                    "cred": tokens["owner"],
                    "plan_id": plan["plan_id"],
                }
                if key is not None:
                    body["idempotency_key"] = key
                status, parsed, _ = post("/api/submit", body)
                return status, parsed

            def plan_item(item_id: str) -> dict:
                status, plan, _ = post(
                    "/api/plan",
                    {"interface_version": INTERFACE, "cred": tokens["owner"], "id": item_id, "op": "install", "scope": "user"},
                )
                safe_assert(status == 200, f"plan {item_id} failed: {status} {plan.get('code')}")
                return plan

            # V-05: CLI installs auto-scape, host previews/submits auto-edit.
            cli_scap = run_auto(auto, state, ["install", "auto-scape", "--yes"], env_extra=cli_env)
            safe_assert(cli_scap.get("state") == "succeeded", f"CLI install auto-scape failed: {cli_scap.get('state')}")
            scap_task = cli_scap["task_id"]
            safe_assert(cli_scap["after"]["version"] == "0.1.0", "auto-scape version")
            scap_app = root_env / "apps" / "auto-scape"
            safe_assert((scap_app / "auto-scape.exe").is_file(), "auto-scape payload missing")
            safe_assert((scap_app / ".auto-install.json").is_file(), "auto-scape receipt missing")
            scap_launcher = root_env / "bin" / "auto-scape.exe"
            safe_assert(scap_launcher.is_file(), "auto-scape launcher missing")
            scap_tree_before = _app_tree(scap_app)

            edit_plan = plan_item("auto-edit")
            safe_assert(edit_plan["target"]["provider"] == "auto-pacs", "auto-edit provider")
            status, edit_receipt = submit_plan(edit_plan, "host-edit-1")
            safe_assert(status == 200 and edit_receipt.get("status") == "created", "host submit auto-edit")
            edit_task_id = edit_receipt["task_id"]
            # The HTTP connection closes here; reconnect and read the same task.
            host_edit = host_task(edit_task_id)
            safe_assert(host_edit.get("state") == "succeeded", f"host auto-edit task failed: {host_edit.get('failure')}")
            cli_edit = run_auto(auto, state, ["install", "task", edit_task_id], env_extra=cli_env)
            safe_assert(cli_edit.get("state") == "succeeded", "CLI task readback")
            for field in ("task_id", "id", "op", "state", "target", "after"):
                safe_assert(cli_edit.get(field) == host_edit.get(field), f"host/CLI task field mismatch: {field}")
            edit_app = root_env / "apps" / "auto-edit"
            safe_assert((edit_app / "auto-edit.exe").is_file(), "auto-edit payload missing")
            safe_assert((edit_app / ".auto-install.json").is_file(), "auto-edit receipt missing")
            safe_assert((root_env / "bin" / "auto-edit.exe").is_file(), "auto-edit launcher missing")
            launcher_result = subprocess.run([str(scap_launcher)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)
            safe_assert(launcher_result.returncode == 0 and bool(launcher_result.stdout), "installed launcher did not forward execution")

            status, host_inv, _ = get("/api/inventory?interface_version=auto.install%2F1")
            safe_assert(status == 200, "host inventory")
            cli_inv = run_auto(auto, state, ["install", "inventory"], env_extra=cli_env)
            host_entries = {entry["package_id"]: entry for entry in host_inv.get("entries", [])}
            cli_entries = {entry["package_id"]: entry for entry in cli_inv.get("entries", [])}
            for item in ("auto-scape", "auto-edit"):
                safe_assert(item in host_entries and item in cli_entries, f"inventory missing {item}")
                safe_assert(host_entries[item] == cli_entries[item], f"host/CLI inventory mismatch for {item}")
                safe_assert(host_entries[item].get("ownership") == "managed", f"{item} ownership")
            scap_tree_after = _app_tree(scap_app)
            safe_assert(scap_tree_before == scap_tree_after, "CLI-installed app changed after host install")
            checked.append("V-05 CLI + host share task, inventory, root, files and launcher")

            # V-06: repeated plan/key, conflict, stale revision, interleave, retry.
            dup_plan = plan_item("p010-dup")
            status, dup_first = submit_plan(dup_plan, "dup-key")
            safe_assert(status == 200 and dup_first.get("status") == "created", "first dup submit")
            status, dup_second = submit_plan(dup_plan, "dup-key")
            safe_assert(status == 200 and dup_second.get("task_id") == dup_first.get("task_id"), "same plan/key must reuse task")
            safe_assert(dup_second.get("status") == "existing", "same plan/key status existing")
            host_task(dup_first["task_id"])
            checked.append("V-06 repeated plan/key yields one task")

            new_plan = plan_item("p010-new")
            status, conflict = submit_plan(new_plan, "dup-key")
            safe_assert(status == 409 and conflict.get("code") == "idempotency_conflict", f"idempotency conflict: {conflict}")
            safe_assert(not (root_env / "apps" / "p010-new").exists(), "conflict activated p010-new")
            checked.append("V-06 idempotency conflict leaves target inactive")

            seq2_artifacts = list(artifacts) + [build_fixture_artifact(archives, exe_bytes, "p010-extra", "1.0.0")]
            write_fixture_index(index_path, 2, seq2_artifacts)
            status, stale = submit_plan(new_plan, "stale-key")
            safe_assert(status == 409 and stale.get("code") == "state_changed", f"stale plan: {stale}")
            safe_assert(not (root_env / "apps" / "p010-new").exists(), "stale plan activated p010-new")
            checked.append("V-06 changed catalog revision rejects the old plan")

            new_plan2 = plan_item("p010-new")
            extra_plan = plan_item("p010-extra")
            status, new_receipt = submit_plan(new_plan2, "interleave-a")
            safe_assert(status == 200, f"interleave submit a: {new_receipt}")
            status, extra_receipt = submit_plan(extra_plan, "interleave-b")
            safe_assert(status == 200, f"interleave submit b: {extra_receipt}")
            safe_assert(host_task(new_receipt["task_id"]).get("state") == "succeeded", "interleave task a")
            safe_assert(host_task(extra_receipt["task_id"]).get("state") == "succeeded", "interleave task b")
            safe_assert((root_env / "apps" / "p010-new" / "p010-new.exe").is_file(), "interleave app a")
            safe_assert((root_env / "apps" / "p010-extra" / "p010-extra.exe").is_file(), "interleave app b")
            checked.append("V-06 two independent background tasks both complete")

            retry_plan = plan_item("p010-retry")
            safe_assert(retry_plan.get("target_version") == "0.1.0", "retry initial version")
            status, retry_fail_receipt = submit_plan(retry_plan, "retry-fail")
            safe_assert(status == 200, "retry fail submit")
            failed = host_task(retry_fail_receipt["task_id"])
            safe_assert(failed.get("state") == "failed", f"bad manifest task should fail: {failed.get('state')}")
            safe_assert(failed.get("failure", {}).get("retryable") is True, "failed task must be retryable")
            safe_assert(not (root_env / "apps" / "p010-retry").exists(), "failed install created a payload")
            tasks_before_retry = get("/api/tasks?interface_version=auto.install%2F1")[1].get("tasks", [])
            retry_ok_artifact = build_fixture_artifact(archives, exe_bytes, "p010-retry", "0.2.0")
            write_fixture_index(index_path, 3, [a for a in seq2_artifacts if a["id"] != "p010-retry"] + [retry_ok_artifact])
            status, retry_plan, _ = post(
                "/api/retry",
                {"interface_version": INTERFACE, "cred": tokens["owner"], "task_id": retry_fail_receipt["task_id"]},
            )
            safe_assert(status == 200 and retry_plan.get("target_version") == "0.2.0", f"host retry preview: {status} {retry_plan.get('code')}")
            tasks_after_preview = get("/api/tasks?interface_version=auto.install%2F1")[1].get("tasks", [])
            safe_assert(len(tasks_after_preview) == len(tasks_before_retry), "retry preview must not submit a task")
            status, retry_receipt = submit_plan(retry_plan, "retry-ok")
            safe_assert(status == 200, "retry submit")
            retry_done = host_task(retry_receipt["task_id"])
            safe_assert(retry_done.get("state") == "succeeded", f"retry task failed: {retry_done.get('failure')}")
            safe_assert((root_env / "apps" / "p010-retry" / "p010-retry.exe").is_file(), "retry payload missing")
            safe_assert(_app_tree(scap_app) == scap_tree_before, "existing auto-scape tree changed after retry")
            safe_assert((root_env / "apps" / "auto-edit" / "auto-edit.exe").is_file(), "existing auto-edit changed")
            status, rejected, _ = post(
                "/api/retry",
                {"interface_version": INTERFACE, "cred": tokens["owner"], "task_id": scap_task},
            )
            safe_assert(status == 403 and rejected.get("code") == "unsupported_action", "succeeded task retry must be refused")
            checked.append("V-06 retryable failure previews, confirms, succeeds and preserves existing apps")

            status, final_tasks, _ = get("/api/tasks?interface_version=auto.install%2F1")
            safe_assert(status == 200, "final host tasks")
            cli_tasks = run_auto(auto, state, ["install", "tasks"], env_extra=cli_env)
            safe_assert(
                {t["task_id"] for t in final_tasks.get("tasks", [])}
                == {t["task_id"] for t in cli_tasks.get("tasks", [])},
                "host/CLI task lists diverged",
            )
            safe_assert(proc.poll() is None, f"host exited during real install: {host_log_text(log_path)}")
            checked.append("V-06 host remains alive and CLI sees the same task set")

            path_after = _path_snapshot()
            real_root_after = _dir_snapshot(real_auto_root)
            safe_assert(path_before == path_after, "user PATH changed during isolated profile run")
            safe_assert(real_root_before == real_root_after, "real user install directory changed")
            checked.append("V-07 user PATH and real install directory remain unchanged")

            return {
                "mode": "real-install",
                "host": str(host),
                "auto": str(auto),
                "profile_root": str(root_env),
                "tasks": final_tasks.get("tasks", []),
                "inventory": host_inv.get("entries", []),
                "checks": checked,
            }
        finally:
            stop_host(proc)


def main() -> int:
    parser = argparse.ArgumentParser(description="PLAN-010 Auto Store host acceptance")
    parser.add_argument("--host", required=True, help="absolute path to auto-install-ui-host")
    parser.add_argument("--auto", default="", help="absolute path to Core auto (required for online modes)")
    parser.add_argument("--mode", required=True, choices=("fixture", "stable-readonly", "network-fault", "real-install"))
    parser.add_argument("--trust", default=None, help="optional path to AutoPacs catalog/stable-trust.json")
    args = parser.parse_args()
    if args.mode != "fixture":
        safe_assert(bool(args.auto), "--auto is required for online modes")
    try:
        if args.mode == "fixture":
            result = mode_fixture(args)
        elif args.mode == "stable-readonly":
            result = mode_stable_readonly(args)
        elif args.mode == "real-install":
            result = mode_real_install(args)
        else:
            result = mode_network_fault(args)
        result["ok"] = True
        print(json.dumps(result, ensure_ascii=False, indent=2))
        return 0
    except Exception as exc:
        print(json.dumps({"ok": False, "mode": args.mode, "error": str(exc)}, ensure_ascii=False, indent=2))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
