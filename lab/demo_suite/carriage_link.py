"""Demo-only transparent link for pinned TLS. Never terminates or decodes TLS."""

import contextlib
import socket
import socketserver
import threading
import time
from collections.abc import Callable

from _shared.browser import RATE


class CarriageLink:
    def __init__(self, stack: contextlib.ExitStack, target: str, delay_us: int, emit: Callable[[int, int, bool], None]):
        self.cut = threading.Event()
        host, port = target.rsplit(":", 1)

        def forward(src: socket.socket, dst: socket.socket, reverse: bool, cut: threading.Event) -> None:
            try:
                while data := src.recv(32768):
                    if cut.is_set():
                        break
                    duration = delay_us + (len(data) * 8_000_000 + RATE - 1) // RATE
                    deadline = time.monotonic() + duration / 1e6
                    start = time.time_ns() // 1000
                    emit(start, duration, reverse)
                    if cut.wait(max(0, deadline - time.monotonic())):
                        emit(start, 0, reverse)
                        break
                    dst.sendall(data)
            except OSError:
                pass
            finally:
                with contextlib.suppress(OSError):
                    dst.shutdown(socket.SHUT_WR)

        class Bridge(socketserver.BaseRequestHandler):
            def handle(handler) -> None:
                cut = self.cut
                if cut.is_set():
                    return
                with socket.create_connection((host, int(port)), timeout=6) as upstream:
                    handler.request.settimeout(6)
                    reply = threading.Thread(target=forward, args=(upstream, handler.request, False, cut), daemon=True)
                    reply.start()
                    forward(handler.request, upstream, True, cut)
                    reply.join()

        server = stack.enter_context(socketserver.ThreadingTCPServer(("127.0.0.1", 0), Bridge))
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True).start()
        stack.callback(server.shutdown)
        self.addr = f"127.0.0.1:{server.server_address[1]}"

    def set_up(self, up: bool) -> None:
        if not up:
            self.cut.set()
        elif self.cut.is_set():
            self.cut = threading.Event()
