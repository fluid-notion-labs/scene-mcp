#!/usr/bin/env python3
"""Quick check: set_photo_camera / clear_photo_camera / camera-aware list."""
import json, os, subprocess, sys, urllib.request

BASE = os.environ["SCENE_API_BASE"]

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

send("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}})
recv()
send("notifications/initialized", notify=True)

photos = json.load(urllib.request.urlopen(f"{BASE}/api/photos"))["photos"]
pid = photos[-1]["id"]

listing = "".join(c.get("text", "") for c in call("get_viewer_photos"))
assert "set_photo_camera" in listing, listing

r = call("set_photo_camera", {"id": pid, "position": [0.0, 1.6, 0.0],
                              "target": [3.0, 0.0, 5.0], "fov": 65.0})
print("".join(c.get("text", "") for c in r))
photos = json.load(urllib.request.urlopen(f"{BASE}/api/photos"))["photos"]
cam = [q for q in photos if q["id"] == pid][0]["camera"]
assert cam and abs(cam["fov"] - 65.0) < 0.01, cam

listing = "".join(c.get("text", "") for c in call("get_viewer_photos"))
assert "camera set" in listing, listing
print("list shows camera pose ✓")

r = call("clear_photo_camera", {"id": pid})
photos = json.load(urllib.request.urlopen(f"{BASE}/api/photos"))["photos"]
assert [q for q in photos if q["id"] == pid][0]["camera"] is None
r = call("set_photo_camera", {"id": pid, "position": [1.0, 1.5, 2.0], "target": [0.0, 0.0, 0.0]})
photos = json.load(urllib.request.urlopen(f"{BASE}/api/photos"))["photos"]
cam = [q for q in photos if q["id"] == pid][0]["camera"]
assert abs(cam["fov"] - 50.0) < 0.01, cam
print("clear + default fov=50 ✓")
print("OK: camera pose pipeline works (MCP → scene-api → viewer data)")
p.terminate()
