#!/usr/bin/env python3
"""Demo add-on: open the exported birdhouse GLB through the MCP tools and
add a birdbath next to it. Run from the repo root with scene-api
listening on :8787:

    SCENE_API_URL=http://127.0.0.1:8787/api/scene python3 tests/demo_birdbath.py
"""
import json
import os
import subprocess
import sys

SCENE_API_URL = os.environ.get("SCENE_API_URL", "http://127.0.0.1:8787/api/scene")

p = subprocess.Popen(
    ["cargo", "run", "-q", "-p", "scene-mcp"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    env={**os.environ, "SCENE_API_URL": SCENE_API_URL},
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
                    "clientInfo": {"name": "demo", "version": "0"}})
recv()
send("notifications/initialized", notify=True)

tree = call("scene_open", {"path": "/tmp/birdhouse.glb"})
print(tree)

call("create_group", {"name": "birdbath"})
# pedestal
call("add_primitive", {"kind": "cylinder", "name": "pedestal",
                       "dimensions": [0.05, 0.45], "parent": 9,
                       "position": [0.6, 0.225, 0.1]})
call("set_part_info", {"id": 10, "part_id": "bath-terracotta",
                       "category": "birdcare", "unit": "each", "quantity": 1,
                       "notes": "terracotta pedestal, 45 cm"})
# bowl on top: a shallow wide cylinder with a smaller inner one to read
# as hollow from above
call("add_primitive", {"kind": "cylinder", "name": "bowl",
                       "dimensions": [0.16, 0.06], "parent": 9,
                       "position": [0.6, 0.48, 0.1]})
call("add_primitive", {"kind": "cylinder", "name": "bowl-inner",
                       "dimensions": [0.13, 0.065], "parent": 9,
                       "position": [0.6, 0.482, 0.1]})
call("set_part_info", {"id": 12, "part_id": "bath-terracotta",
                       "category": "birdcare", "unit": "each", "quantity": 1})

print("--- final tree ---")
print(call("get_tree"))
call("export_glb", {"path": "/tmp/birdhouse.glb"})
print("exported; scene pushed to", SCENE_API_URL)
