#!/usr/bin/env python3
"""Test/demo of the viewer log relay: viewer → scene-api → scene-mcp → agent.

1. Post viewer-style log entries to scene-api (as the browser does).
2. Start scene-mcp (which polls scene-api every second).
3. Call the get_viewer_logs MCP tool and verify the entries come back.

Run from the repo root with scene-api already listening on :8787 (or set
SCENE_API_URL). Prints the tool result and exits non-zero on mismatch.
"""
import json
import os
import subprocess
import sys
import time
import urllib.request

BASE = os.environ.get("SCENE_API_BASE", "http://127.0.0.1:8787")

# --- 1. post log entries like the viewer does (batched POST /api/log) ------
entries = [
    {"ts_ms": 1000, "level": "info", "message": "viewer 0.5-logs started (log level debug)"},
    {"ts_ms": 1100, "level": "debug", "message": "SSE connect http://127.0.0.1:8787/api/events"},
    {"ts_ms": 1200, "level": "info", "message": "SSE changed (version 3) → refetching GLB"},
    {"ts_ms": 1300, "level": "debug", "message": "live scene: parsing 28436 bytes"},
    {"ts_ms": 1400, "level": "error", "message": "parse error: unexpected token"},
]
req = urllib.request.Request(
    f"{BASE}/api/log",
    data=json.dumps({"entries": entries}).encode(),
    headers={"Content-Type": "application/json"},
    method="POST",
)
with urllib.request.urlopen(req) as resp:
    assert resp.status == 204, f"POST /api/log -> {resp.status}"

# --- 2/3. start scene-mcp over stdio and call get_viewer_logs --------------
p = subprocess.Popen(
    ["cargo", "run", "-q", "-p", "scene-mcp"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    env={**os.environ, "SCENE_API_BASE": BASE},
    text=True, bufsize=1,
)
_next_id = 0
def send(method, params=None, notify=False):
    global _next_id
    msg = {"jsonrpc": "2.0", "method": method}
    if params is not None:
        msg["params"] = params
    if not notify:
        _next_id += 1
        msg["id"] = _next_id
    p.stdin.write(json.dumps(msg) + "\n")

def recv():
    for line in p.stdout:
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        if "id" in msg:
            return msg
    raise RuntimeError("server closed")

def call(tool, args=None):
    send("tools/call", {"name": tool, "arguments": args or {}})
    resp = recv()
    if "error" in resp:
        sys.exit(f"{tool} failed: {resp['error']}")
    return "".join(c.get("text", "") for c in resp["result"]["content"])

send("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}})
recv()
send("notifications/initialized", notify=True)

# The poller runs on a 1s cadence; give it two cycles to pick the batch up.
time.sleep(2.5)
out = call("get_viewer_logs")

lines = [l for l in out.splitlines() if l.startswith("[")]
assert len(lines) >= 5, f"expected >=5 entries, got {len(lines)}:\n{out}"
assert all(m in out for m in
           ["SSE connect", "version 3", "28436 bytes", "parse error"]), out
print(out)
print("OK: viewer log relay works (viewer → scene-api → scene-mcp → tool)")
