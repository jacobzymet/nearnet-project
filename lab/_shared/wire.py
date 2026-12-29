"""Shared length-prefixed JSON framing and pinned loopback mTLS client helpers."""

from __future__ import annotations

import json
import socket
import ssl
import struct
from pathlib import Path
from typing import Any

from .checks import require


def encode_wire_frame(obj: dict[str, Any], *, compact: bool = False) -> bytes:
    """Encode a JSON object as 4-byte big-endian length + UTF-8 JSON body."""
    if compact:
        body = json.dumps(obj, separators=(",", ":")).encode("utf-8")
    else:
        body = json.dumps(obj).encode("utf-8")
    return struct.pack(">I", len(body)) + body


def read_exact(sock: socket.socket, n: int) -> bytes:
    """Read exactly n bytes from a socket or raise EOFError."""
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise EOFError(f"EOF after {len(buf)}/{n} bytes")
        buf.extend(chunk)
    return bytes(buf)


def read_wire_frame(sock: socket.socket) -> tuple[bytes, dict[str, Any]]:
    """Read one length-prefixed JSON frame, returning its raw bytes and decoded object."""
    hdr = read_exact(sock, 4)
    (length,) = struct.unpack(">I", hdr)
    body = read_exact(sock, length)
    return hdr + body, json.loads(body.decode("utf-8"))


def mtls_client_context(
    client_cert: Path | None = None, client_key: Path | None = None, *, ca_file: Path | None = None
) -> ssl.SSLContext:
    """Create a TLS 1.3 client context for loopback mTLS test connections."""
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.maximum_version = ssl.TLSVersion.TLSv1_3
    ctx.check_hostname = False
    if ca_file is not None:
        ctx.verify_mode = ssl.CERT_REQUIRED
        ctx.load_verify_locations(cafile=str(ca_file))
    else:
        # Server identity is verified explicitly via exact out-of-band DER pinning.
        ctx.verify_mode = ssl.CERT_NONE
    if client_cert is not None and client_key is not None:
        ctx.load_cert_chain(certfile=str(client_cert), keyfile=str(client_key))
    return ctx


def split_loopback_addr(addr: str) -> tuple[str, int]:
    """Split ``host:port`` and require a 127.0.0.1 loopback target."""
    host, port_s = addr.rsplit(":", 1)
    require(host == "127.0.0.1", f"Refusing non-loopback target: {host}")
    return host, int(port_s)


def connect_loopback_mtls(
    addr: str,
    ctx: ssl.SSLContext,
    *,
    server_hostname: str = "nearnet.peer",
    timeout: float = 5.0,
    require_loopback: bool = True,
) -> ssl.SSLSocket:
    """Open a loopback TCP socket and wrap it with the given TLS client context."""
    host, port_s = addr.rsplit(":", 1)
    if require_loopback:
        require(host == "127.0.0.1", f"Refusing non-loopback target: {host}")
    raw = socket.create_connection((host, int(port_s)), timeout=timeout)
    try:
        raw.settimeout(timeout)
    except Exception:
        raw.close()
        raise
    try:
        tls_sock = ctx.wrap_socket(raw, server_hostname=server_hostname)
    except Exception:
        raw.close()
        raise
    try:
        tls_sock.settimeout(timeout)
    except Exception:
        tls_sock.close()
        raise
    return tls_sock
