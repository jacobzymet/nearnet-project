"""Subprocess command, draining, resource measurement, and cleanup helpers."""

from __future__ import annotations

import os
import subprocess as sp
import sys
import threading
import time
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any, BinaryIO

DEFAULT_CMD_TIMEOUT_S = 30.0
BUILD_TIMEOUT_S = 900.0
PROBE_TIMEOUT_S = 300.0


@dataclass(frozen=True)
class ProcessResult:
    """Completed subprocess output and resource usage."""

    returncode: int
    stdout: bytes
    stderr: bytes
    wall_s: float
    cpu_s: float
    rss_bytes: int


def _drain_pipe(stream: BinaryIO | None, sink: bytearray, errors: list[BaseException]) -> None:
    if stream is None:
        return
    try:
        while True:
            chunk = stream.read(65536)
            if not chunk:
                break
            sink.extend(chunk)
    except (OSError, ValueError) as exc:
        errors.append(exc)
    finally:
        try:
            stream.close()
        except OSError:
            pass


def _write_stdin(stream: BinaryIO | None, data: bytes) -> None:
    if stream is None:
        return
    try:
        stream.write(data)
    except (OSError, ValueError):
        pass
    finally:
        try:
            stream.close()
        except OSError:
            pass


def run_captured(
    cmd: Sequence[str | os.PathLike[str]],
    *,
    cwd: Path | None = None,
    timeout: float | None = None,
    stdin_text: str | None = None,
    stdout_file: BinaryIO | None = None,
    check: bool = False,
) -> ProcessResult:
    """Run a command while draining stdout/stderr, closing pipes, and measuring rusage.

    With stdout_file, stream output directly to disk and return empty stdout.
    Both output pipes are drained concurrently so heavy output on either stream cannot
    deadlock while waiting for the child to exit. Resource usage is collected with
    ``os.wait4`` so CPU time and peak RSS are attributed to this exact child process.
    """
    started = time.perf_counter()
    proc = sp.Popen(
        list(cmd),
        cwd=cwd,
        stdin=sp.PIPE if stdin_text is not None else sp.DEVNULL,
        stdout=sp.PIPE if stdout_file is None else stdout_file,
        stderr=sp.PIPE,
    )
    stdout_buf = bytearray()
    stderr_buf = bytearray()
    errors: list[BaseException] = []
    threads = [threading.Thread(target=_drain_pipe, args=(proc.stderr, stderr_buf, errors), daemon=True)]
    if proc.stdout is not None:
        threads.append(threading.Thread(target=_drain_pipe, args=(proc.stdout, stdout_buf, errors), daemon=True))
    for thread in threads:
        thread.start()
    if stdin_text is not None:
        threading.Thread(target=_write_stdin, args=(proc.stdin, stdin_text.encode("utf-8")), daemon=True).start()

    timeout_exc: sp.TimeoutExpired | None = None
    deadline = None if timeout is None else time.monotonic() + timeout
    poll_interval = 0.002
    status = 0
    usage: Any = None
    try:
        while True:
            pid, wait_status, rusage = os.wait4(proc.pid, os.WNOHANG)
            if pid != 0:
                status = wait_status
                usage = rusage
                break
            if deadline is not None and time.monotonic() >= deadline:
                assert timeout is not None
                timeout_exc = sp.TimeoutExpired(list(cmd), timeout)
                proc.kill()
                _, status, usage = os.wait4(proc.pid, 0)
                break
            time.sleep(poll_interval)
            poll_interval = min(poll_interval * 1.5, 0.02)
        proc.returncode = os.waitstatus_to_exitcode(status)
        for thread in threads:
            thread.join(timeout=5.0)
    finally:
        if proc.poll() is None:
            terminate_process(proc, timeout=0.5, kill_timeout=1.0, close_pipes=False)
        # Always close every pipe handle, including on timeout or unexpected errors.
        for stream in (proc.stdin, proc.stdout, proc.stderr):
            if stream is not None and not stream.closed:
                try:
                    stream.close()
                except OSError:
                    pass

    wall_s = time.perf_counter() - started
    stdout = bytes(stdout_buf)
    stderr = bytes(stderr_buf)
    if timeout_exc is not None:
        timeout_exc.output = stdout
        timeout_exc.stderr = stderr
        raise timeout_exc
    rss_scale = 1 if sys.platform == "darwin" else 1024
    result = ProcessResult(
        returncode=proc.returncode,
        stdout=stdout,
        stderr=stderr,
        wall_s=wall_s,
        cpu_s=(usage.ru_utime + usage.ru_stime) if usage is not None else 0.0,
        rss_bytes=int(usage.ru_maxrss * rss_scale) if usage is not None else 0,
    )
    if check and result.returncode != 0:
        raise sp.CalledProcessError(
            result.returncode,
            list(cmd),
            output=result.stdout.decode("utf-8", errors="replace"),
            stderr=result.stderr.decode("utf-8", errors="replace"),
        )
    return result


def run_cmd(
    cmd: Sequence[str | os.PathLike[str]],
    *,
    cwd: Path | None = None,
    timeout: float = DEFAULT_CMD_TIMEOUT_S,
    stdin_text: str | None = None,
    strip: bool = True,
) -> str:
    """Run a command and return stdout, raising on a non-zero exit or timeout."""
    result = run_captured(cmd, cwd=cwd, timeout=timeout, stdin_text=stdin_text, check=True)
    stdout = result.stdout.decode("utf-8", errors="replace")
    return stdout.strip() if strip else stdout


def terminate_process(
    proc: sp.Popen[Any] | None, *, timeout: float = 3.0, kill_timeout: float = 2.0, close_pipes: bool = False
) -> None:
    """Terminate a child process, escalating to kill after timeout, and optionally close pipes."""
    if proc is None:
        return
    try:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=timeout)
            except sp.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=kill_timeout)
    finally:
        if close_pipes:
            for stream in (proc.stdin, proc.stdout, proc.stderr):
                if stream is not None and not stream.closed:
                    try:
                        stream.close()
                    except OSError:
                        pass


def cli_flags(**values: str) -> list[str]:
    """Convert named options to CLI pairs, including reserved names such as in_."""
    return [part for key, value in values.items() for part in ("--" + key.removesuffix("_").replace("_", "-"), value)]
