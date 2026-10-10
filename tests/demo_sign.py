#!/usr/bin/env python3
"""Demo add-on: add a garden welcome sign to the birdhouse scene via the
MCP tools. Run from the repo root with scene-api on :8787:

    SCENE_API_URL=http://127.0.0.1:8787/api/scene python3 tests/demo_sign.py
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

call("scene_open", {"path": "/tmp/birdhouse.glb"})
call("create_group", {"name": "welcome-sign"})

call("add_primitive", {"kind": "cylinder", "name": "sign-post",
                       "dimensions": [0.025, 0.65], "parent": 13,
                       "position": [-0.6, 0.325, 0.35]})
call("set_part_info", {"id": 14, "part_id": "sign-post-pine-45",
                       "category": "signage", "unit": "each", "quantity": 1,
                       "notes": "45 mm dowel, 65 cm"})
call("add_primitive", {"kind": "box", "name": "plaque",
                       "dimensions": [0.32, 0.16, 0.02], "parent": 13,
                       "position": [-0.6, 0.55, 0.35]})
call("set_part_info", {"id": 15, "part_id": "sign-plywood-12",
                       "category": "signage", "unit": "each", "quantity": 1,
                       "notes": "12 mm plywood, engraved 'WELCOME'"})
# little roof over the plaque so it survives the rain
call("add_primitive", {"kind": "box", "name": "sign-roof",
                       "dimensions": [0.36, 0.02, 0.12], "parent": 13,
                       "position": [-0.6, 0.65, 0.35]})
call("set_transform", {"id": 16, "rotation": [0.2588, 0, 0, 0.9659]})
call("set_part_info", {"id": 16, "part_id": "sign-plywood-12",
                       "category": "signage", "unit": "each", "quantity": 1})

print("--- final tree ---")
print(call("get_tree"))
call("export_glb", {"path": "/tmp/birdhouse.glb"})
print("exported; scene pushed to", SCENE_API_URL)
