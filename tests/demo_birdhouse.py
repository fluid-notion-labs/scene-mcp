#!/usr/bin/env python3
"""Demo: author a scene through the MCP tools while scene-api watches.

Run (from repo root, scene-api already listening on :8787):

    SCENE_API_URL=http://127.0.0.1:8787/api/scene python3 tests/demo_birdhouse.py

Each mutating tool call pushes the whole scene to scene-api, which bumps
its version; browsers connected to the viewer's Live mode refetch
automatically.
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

call("scene_new", {"path": "/tmp/birdhouse.glb"})
call("create_group", {"name": "birdhouse"})

# post: a pine pole planted in the ground
call("add_primitive", {"kind": "cylinder", "name": "post",
                       "dimensions": [0.06, 1.2], "parent": 1,
                       "position": [0, 0.6, 0]})
call("set_part_info", {"id": 2, "part_id": "post-pine-90x90",
                       "category": "birdhouse", "unit": "each", "quantity": 1,
                       "notes": "90 x 90 mm post, 1.2 m"})
call("create_group", {"name": "house", "parent": 1})

# body: an open-fronted box sitting on the post
call("add_primitive", {"kind": "box", "name": "body",
                       "dimensions": [0.25, 0.22, 0.25], "parent": 3,
                       "position": [0, 1.32, 0]})
call("set_part_info", {"id": 4, "part_id": "birdhouse-pine-19",
                       "category": "birdhouse", "unit": "each", "quantity": 1,
                       "notes": "19 mm pine boards, 250 x 220 x 250"})

# entrance hole: a dark cylinder bored through the front face
call("add_primitive", {"kind": "cylinder", "name": "entrance",
                       "dimensions": [0.035, 0.27], "parent": 3,
                       "position": [0, 1.36, 0]})
call("set_transform", {"id": 5, "rotation": [0.7071, 0, 0, 0.7071]})

# perch: a thin dowel poking out under the entrance
call("add_primitive", {"kind": "cylinder", "name": "perch",
                       "dimensions": [0.008, 0.2], "parent": 3,
                       "position": [0, 1.27, 0.18]})
call("set_transform", {"id": 6, "rotation": [0.7071, 0, 0, 0.7071]})

# roof: two slanted slabs
call("add_primitive", {"kind": "box", "name": "roof-front",
                       "dimensions": [0.32, 0.02, 0.17], "parent": 3,
                       "position": [0, 1.48, 0.062]})
call("set_transform", {"id": 7, "rotation": [0.2588, 0, 0, 0.9659]})
call("add_primitive", {"kind": "box", "name": "roof-back",
                       "dimensions": [0.32, 0.02, 0.17], "parent": 3,
                       "position": [0, 1.48, -0.062]})
call("set_transform", {"id": 8, "rotation": [-0.2588, 0, 0, 0.9659]})
call("set_part_info", {"id": 7, "part_id": "roof-pine-19",
                       "category": "birdhouse", "unit": "each", "quantity": 2,
                       "notes": "19 mm pine, 320 x 170, cut at 30 degrees"})

print("--- final tree ---")
print(call("get_tree"))
print("--- BOM ---")
print(call("bill_of_materials"))
call("export_glb", {"path": "/tmp/birdhouse.glb"})
print("exported /tmp/birdhouse.glb; scene pushed to", SCENE_API_URL)
