#!/usr/bin/env python3
"""Container-only readiness supervisor and real HTTP/MCP protocol probe."""
import http.client
import json
import os
from pathlib import Path
import select
import subprocess
import sys


def daemon():
    read, write = os.pipe()
    pid = os.fork()
    if pid:
        os.close(write)
        try:
            if not select.select([read], [], [], 15)[0] or os.read(read, 100) != b"ready\n":
                raise RuntimeError("daemon did not emit valid bounded readiness")
        finally:
            os.close(read)
        return
    os.close(read)
    # Detach the supervisor's Docker exec pipes. Only the private readiness pipe
    # survives until the daemon emits its JSON event; diagnostics stay private.
    null = os.open("/dev/null", os.O_RDWR)
    for fd in (0, 1, 2):
        os.dup2(null, fd)
    os.close(null)
    log = open("/fixture/data/daemon.log", "xb", buffering=0)
    os.chmod("/fixture/data/daemon.log", 0o600)
    process = subprocess.Popen([
        "dutkitd", "serve", "--config", "/fixture/data/lab.toml",
        "--runtime-dir", "/fixture/data/runtime", "--credentials", "/fixture/data/credentials.json",
        "--mock-fixtures", "/fixture/data/fixtures.json", "--listen-port", "8765",
        "--allow-host", "127.0.0.1:18765"], stdout=log, stderr=subprocess.PIPE,
        start_new_session=True)
    data = b""
    ready = False
    while True:
        chunk = os.read(process.stderr.fileno(), 4096)
        if not chunk:
            break
        log.write(chunk)
        if not ready:
            data += chunk
            if len(data) > 65536:
                break
            while b"\n" in data:
                line, data = data.split(b"\n", 1)
                try:
                    event = json.loads(line)
                except ValueError:
                    continue
                if event == {"event": "ready", "address": "127.0.0.1:8765", "backend": "mock"}:
                    os.write(write, b"ready\n")
                    os.close(write)
                    ready = True
    if not ready:
        os.close(write)
    os._exit(0)


def envelope(value):
    if not isinstance(value, dict) or value.get("ok") is not True or "data" not in value:
        raise RuntimeError("missing successful product domain envelope")
    return value["data"]


def response_json(raw):
    if raw.lstrip().startswith(b"{"):
        return json.loads(raw)
    messages = []
    for event in raw.replace(b"\r\n", b"\n").split(b"\n\n"):
        data = b"\n".join(line[5:].lstrip(b" ") for line in event.splitlines()
                          if line.startswith(b"data:")).strip()
        # rmcp may send an empty priming SSE event before the response.
        if data:
            messages.append(json.loads(data))
    if len(messages) != 1:
        raise RuntimeError("expected one bounded MCP response")
    return messages[0]


def protocol(port=18765):
    token = Path("/fixture/token").read_text().strip()
    session = None
    protocol_version = "2025-03-26"

    def request(method, path, body=None, authenticated=True, expected=200):
        nonlocal session
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        headers = {"Accept": "application/json, text/event-stream"}
        if authenticated:
            headers["Authorization"] = "Bearer " + (token if authenticated is True else "0" * 64)
        if session:
            headers["Mcp-Session-Id"] = session
            headers["MCP-Protocol-Version"] = protocol_version
        if body is not None:
            headers["Content-Type"] = "application/json"
        connection.request(method, path, json.dumps(body) if body is not None else None, headers)
        response = connection.getresponse()
        if response.status != expected:
            raise RuntimeError(f"protocol status {response.status}, expected {expected}")
        session = response.getheader("mcp-session-id") or session
        # SSE POST responses close after the JSON-RPC response. Never issue an
        # unbounded GET event stream or transparently retry a failed operation.
        raw = response.read(1048576)
        connection.close()
        if not raw:
            return None
        return response_json(raw)

    request("GET", "/api/v1/health", authenticated=False, expected=401)
    request("GET", "/api/v1/health", authenticated="invalid", expected=401)
    request("POST", "/mcp", {"jsonrpc": "2.0", "id": 0, "method": "tools/list"}, authenticated=False, expected=401)
    if envelope(request("GET", "/api/v1/health"))["backend"] != "mock":
        raise RuntimeError("fixture must use the product mock backend")
    initialized = request("POST", "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "dutkit-topology-protocol", "version": "1"}}})
    if "result" not in initialized or not session:
        raise RuntimeError("MCP initialize/session missing")
    protocol_version = initialized["result"]["protocolVersion"]
    request("POST", "/mcp", {"jsonrpc": "2.0", "method": "notifications/initialized"}, expected=202)
    catalog = request("POST", "/mcp", {"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    if not any(tool["name"] == "lab_health" for tool in catalog["result"]["tools"]):
        raise RuntimeError("real product MCP catalog missing lab_health")
    result = request("POST", "/mcp", {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "lab_health", "arguments": {}}})
    if envelope(result["result"]["structuredContent"])["backend"] != "mock":
        raise RuntimeError("MCP product envelope/backend mismatch")
    request("DELETE", "/mcp", expected=202)
    print("PASS protocol initialize/catalog/lab_health and unauthorized HTTP/MCP")


if __name__ == "__main__":
    if sys.argv[1:] == ["daemon"]:
        daemon()
    elif sys.argv[1:2] == ["protocol"] and len(sys.argv) in (2, 3):
        protocol(int(sys.argv[2]) if len(sys.argv) == 3 else 18765)
    else:
        raise SystemExit("unknown container probe mode")
