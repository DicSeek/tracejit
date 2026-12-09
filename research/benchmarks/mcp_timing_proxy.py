"""Forward stdio NDJSON unchanged; record only per-request timing and status."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import time

RECOVERY_TOOLS = {"jit_resume_deopt", "jit_complete_deopt"}


def objects(line):
    try:
        payload = json.loads(line)
    except (UnicodeError, ValueError):
        return ()
    return [item for item in (payload if isinstance(payload, list) else [payload])
            if isinstance(item, dict)]


def proxy(command, log_path):
    log_path.parent.mkdir(parents=True, exist_ok=True)
    pending = {}
    failures = []
    lock = threading.Lock()
    with log_path.open("a", encoding="utf-8", buffering=1) as log, subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    ) as child:
        def upload():
            try:
                for line in sys.stdin.buffer:
                    with lock:
                        for request in objects(line):
                            if "id" in request and "method" in request:
                                params = request.get("params")
                                params = params if isinstance(params, dict) else {}
                                arguments = params.get("arguments")
                                ticket = arguments.get("ticket_id") if isinstance(arguments, dict) else None
                                pending[json.dumps(request["id"])] = (
                                    time.perf_counter_ns(), request["method"],
                                    params.get("name") if request["method"] == "tools/call" else None, ticket,
                                )
                    child.stdin.write(line)
                    child.stdin.flush()
            except (OSError, ValueError) as error:
                failures.append(error)
            finally:
                try:
                    child.stdin.close()
                except OSError:
                    pass

        def record(entry, response, now):
            start, method, tool, request_ticket = entry
            raw = response.get("result")
            body = raw.get("structuredContent") if isinstance(raw, dict) else None
            body = body if isinstance(body, dict) else {}
            elapsed = (now - start) / 1_000_000
            recovery = tool in RECOVERY_TOOLS
            status = body.get("status") or body.get("state")
            if not status:
                status = ("disconnected" if not response else "protocol_error"
                          if "error" in response or (isinstance(raw, dict) and raw.get("isError")) else "ok")
            log.write(json.dumps({
                "method": method, "tool": tool, "elapsed_ms": elapsed,
                "mcp_ms": 0 if recovery else elapsed, "recovery_ms": elapsed if recovery else 0,
                "status": status, "ticket_id": body.get("ticket_id") or request_ticket,
                "code": body.get("code"),
            }) + "\n")

        sender = threading.Thread(target=upload, daemon=True)
        sender.start()
        try:
            for line in child.stdout:
                now = time.perf_counter_ns()
                with lock:
                    for response in objects(line):
                        if "id" in response and ("result" in response or "error" in response):
                            entry = pending.pop(json.dumps(response["id"]), None)
                            if entry:
                                record(entry, response, now)
                sys.stdout.buffer.write(line)
                sys.stdout.buffer.flush()
        except BrokenPipeError:
            child.terminate()
        finally:
            with lock:
                for entry in pending.values():
                    record(entry, {}, time.perf_counter_ns())
                pending.clear()
        code = child.wait()
        # When the child exits first, a blocked buffered stdin reader cannot be
        # joined and would otherwise hold the interpreter's I/O lock at shutdown.
        if sender.is_alive():
            log.flush()
            os._exit(code or bool(failures))
        return code or bool(failures)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command:
        parser.error("Supply the server command after --")
    return proxy(command, args.log)


if __name__ == "__main__":
    sys.exit(main())
