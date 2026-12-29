"""Signed archive fixture payloads shared by demo, carriage and protocol vectors."""

from typing import Any


def vault_item(
    path: str,
    content_type: str,
    title: str,
    *,
    body_utf8: str | None = None,
    body_b64: str | None = None,
    cache_control: str = "public, max-age=300",
    vary_headers: list[str] | None = None,
    vary_values: dict[str, str] | None = None,
    etag: str | None = None,
    online_only: bool = False,
    private_principal: str | None = None,
    links: list[str] | None = None,
) -> dict[str, Any]:
    return {
        "path": path,
        "content_type": content_type,
        "body_utf8": body_utf8,
        "body_b64": body_b64,
        "cache_control": cache_control,
        "vary_headers": vary_headers or [],
        "vary_values": vary_values or {},
        "etag": etag,
        "online_only": online_only,
        "private_principal": private_principal,
        "title": title,
        "links": links or [],
    }
