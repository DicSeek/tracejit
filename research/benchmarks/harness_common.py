"""Shared subprocess, persistence and stdio MCP support for the benchmarks."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import queue
import subprocess
import threading
import time

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
DEFAULT_BINARY = REPO / "target/release" / ("tracejit.exe" if os.name == "nt" else "tracejit")
BINARY = Path(os.environ.get("TRACEJIT_BIN") or DEFAULT_BINARY).resolve()


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    staging = path.with_name(path.name + ".tmp")
    staging.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    staging.replace(path)
    return path


def read_jsonl(path):
    if not path.exists():
        return []
    with path.open(encoding="utf-8") as stream:
        return [json.loads(line) for line in stream if line.strip()]


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


@contextmanager
def output_lock(path):
    # Lock ownership is released by the OS if a runner is interrupted.
    with path.open("a+b") as handle:
        handle.seek(0)
        if os.name == "nt":
            import msvcrt

            try:
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            except PermissionError as error:
                raise BlockingIOError(str(error)) from error
        else:
            import fcntl

            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def repair_jsonl_tail(path):
    """Keep bytes from an interrupted append and retain all committed samples."""
    if not path.is_file():
        return
    with path.open("rb+") as stream:
        while True:
            offset = stream.tell()
            line = stream.readline()
            if not line:
                return
            if line.endswith(b"\n"):
                continue
            try:
                json.loads(line)
            except (ValueError, UnicodeError):
                with path.with_name(path.name + ".interrupted").open("ab") as history:
                    history.write(line + b"\n")
                stream.truncate(offset)
            else:
                stream.write(b"\n")
            return


def tracejit(data, *args, check=True):
    started = time.perf_counter()
    run = subprocess.run(
        [str(BINARY), "--data-dir", str(data.resolve()), *map(str, args)],
        stdin=subprocess.DEVNULL, capture_output=True, encoding="utf-8", errors="replace", timeout=60,
    )
    ms = (time.perf_counter() - started) * 1000
    if check:
        require(run.returncode == 0, f"tracejit {args[0]}: {run.stderr.strip()}")
    return {"returncode": run.returncode, "elapsed_ms": ms, "stderr": run.stderr.strip(),
            "value": json.loads(run.stdout) if run.returncode == 0 else None}


def local_run(data, case):
    return tracejit(data, "run", "--skill", case.skill, "--workspace-root", case.root,
                    "--params", json.dumps(case.params))


class Mcp:
    """Synchronous test client with bounded waits for the real stdio server."""

    def __init__(self, data):
        self.data = data
        self.next_id = 0
        self.replies = queue.Queue()

    def __enter__(self):
        self.process = subprocess.Popen(
            [str(BINARY), "--data-dir", str(self.data.resolve()), "serve"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8",
        )

        def read():
            for line in self.process.stdout:
                self.replies.put(line)
            self.replies.put(None)

        self.reader = threading.Thread(target=read, daemon=True)
        self.reader.start()
        try:
            self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                    "clientInfo": {"name": "tracejit-benchmarks", "version": "1"}})
            self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        except BaseException:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        self.reader.join()
        self.process.stdout.close()

    def send(self, request):
        self.process.stdin.write(json.dumps(request) + "\n")
        self.process.stdin.flush()

    def rpc(self, method, params):
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        try:
            reply = self.replies.get(timeout=20)
        except queue.Empty as error:
            raise RuntimeError(f"MCP timeout for {method}") from error
        require(reply is not None, f"MCP disconnected during {method}")
        response = json.loads(reply)
        require(response.get("id") == self.next_id and "result" in response, str(response))
        return response["result"]

    def call(self, name, arguments):
        result = self.rpc("tools/call", {"name": name, "arguments": arguments})
        if "structuredContent" in result:
            return result["structuredContent"]
        return json.loads(result["content"][0]["text"])
