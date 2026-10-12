#!/usr/bin/env python3
"""Feature #21 check: set_part_features / get_part_features over MCP stdio,
plus a GLB export/re-open round trip through the actual tool surface.

    cargo build -q -p scene-mcp && python3 tests/demo_features.py
"""
import json, subprocess, sys, tempfile, os

p = subprocess.Popen(
    ["cargo", "run", "-q", "-p", "scene-mcp"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    env={**os.environ, "SCENE_API_URL": ""},
    text=True, bufsize=1,
)
_next_id = 0
def send(method, params=None, notify=False):
    global _next_id
    msg = {"jsonrpc": "2.0", "method": method}
    if params is not None: msg["params"] = params
    if not notify:
        _next_id += 1; msg["id"] = _next_id
    p.stdin.write(json.dumps(msg) + "\n")
def recv():
    for line in p.stdout:
        line = line.strip()
        if not line: continue
        msg = json.loads(line)
        if "id" in msg: return msg
    raise RuntimeError("server closed")
def call(tool, args=None):
    send("tools/call", {"name": tool, "arguments": args or {}})
    resp = recv()
    if "error" in resp: sys.exit(f"{tool} failed: {resp['error']}")
    return resp["result"]["content"]
def text(result):
    return "".join(c.get("text", "") for c in result)

send("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}})
recv()
send("notifications/initialized", notify=True)

glb = os.path.join(tempfile.mkdtemp(), "features.glb")
call("scene_new", {"path": glb})
r = call("add_primitive", {"kind": "box", "name": "Stud",
                           "dimensions": [0.045, 0.09, 2.4],
                           "position": [0.0, 1.2, 0.0]})
sid = int(r[0]["text"].split("id=")[1].split()[0])

features = [
    {"id": "fix.head", "role": "fix", "origin": [0.0, 1.2, 0.0],
     "normal": [0.0, 1.0, 0.0], "u": [1.0, 0.0, 0.0],
     "size": [0.09, 0.045], "note": "2 skew nails", "spacing_mm": 300.0},
    {"id": "attach.lining", "role": "attach", "origin": [0.0, 1.2, 0.045],
     "normal": [0.0, 0.0, 1.0], "u": [1.0, 0.0, 0.0],
     "size": [0.09, 2.4]},
]
print(text(call("set_part_features", {"id": sid, "features": features})))

listing = text(call("get_part_features", {"id": sid}))
assert "fix.head" in listing and "attach.lining" in listing, listing
assert '"role": "attach"' in listing, listing
assert "2 skew nails" in listing, listing
print(listing.splitlines()[0], "...")

# bad role and bad geometry must be rejected
send("tools/call", {"name": "set_part_features", "arguments": {
    "id": sid, "features": [{"id": "x", "role": "weld", "origin": [0, 0, 0],
                             "normal": [0, 0, 1], "u": [1, 0, 0], "size": [1, 1]}]}})
assert "error" in recv(), "bad role accepted"
send("tools/call", {"name": "set_part_features", "arguments": {
    "id": sid, "features": [{"id": "x", "role": "fix", "origin": [0, 0, 0],
                             "normal": [0, 0, 0], "u": [1, 0, 0], "size": [1, 1]}]}})
assert "error" in recv(), "zero normal accepted"

# features visible through node introspection (get_node)
node = json.loads(text(call("get_node", {"id": sid})))
assert [f["id"] for f in node["part"]["features"]] == ["fix.head", "attach.lining"], node

# GLB round trip through the tool surface
print(text(call("export_glb", {})))
call("scene_open", {"path": glb})
tree = json.loads(call("get_tree", {})[1]["text"])
def find_part(t):
    if t["kind"] not in ("group",): return t
    for c in t["children"]:
        f = find_part(c)
        if f: return f
    return None
imported = find_part(tree)
assert imported is not None, tree
rid = imported["id"]
raw = text(call("get_part_features", {"id": rid}))
roundtripped = json.loads(raw[raw.index("\n["):])
assert [(f["id"], f["role"], f["spacing_mm"]) for f in roundtripped] == [
    ("fix.head", "fix", 300.0), ("attach.lining", "attach", None)], roundtripped
print("round trip OK — features intact after export/re-open")

# set_part_info must preserve existing features
call("set_part_info", {"id": rid, "part_id": "stud-90x45-mgp10",
                       "material": {"kind": "timber", "spec": "MGP10"}})
still = text(call("get_part_features", {"id": rid}))
assert "fix.head" in still, "set_part_info wiped features"
print("set_part_info preserves features")

print("all feature-tool checks passed")
