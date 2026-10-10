#!/usr/bin/env python3
"""Test/demo of the reference photo pipeline: viewer → scene-api → agent.

1. Upload a tiny PNG (as the viewer's 📷 Picture button does).
2. Start scene-mcp over stdio.
3. Call get_viewer_photos (list) and get_viewer_photo (image content),
   and verify the returned base64 matches what was uploaded.

Run from the repo root with scene-api already listening on :8787 (or set
SCENE_API_BASE).
"""
import base64
import json
import os
import subprocess
import sys
import time
import urllib.request

BASE = os.environ.get("SCENE_API_BASE", "http://127.0.0.1:8787")

# 1x1 red PNG
PNG_B64 = (
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJ"
    "AAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="
)

# --- 1. upload like the viewer does ----------------------------------------
req = urllib.request.Request(
    f"{BASE}/api/photos",
    data=json.dumps({
        "name": "reference-red-dot.png",
        "data_url": f"data:image/png;base64,{PNG_B64}",
    }).encode(),
    headers={"Content-Type": "application/json"},
    method="POST",
)
with urllib.request.urlopen(req) as resp:
    assert resp.status == 201, f"POST /api/photos -> {resp.status}"

# list via HTTP (what the popup shows)
with urllib.request.urlopen(f"{BASE}/api/photos") as resp:
    photos = json.load(resp)["photos"]
assert len(photos) >= 1, "photo list empty"
assert photos[-1]["name"] == "reference-red-dot.png", photos

# --- 2/3. scene-mcp tools ---------------------------------------------------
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
    return resp["result"]["content"]

send("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}})
recv()
send("notifications/initialized", notify=True)

listing = "".join(c.get("text", "") for c in call("get_viewer_photos"))
assert "reference-red-dot.png" in listing, listing
print(listing)

photo_id = photos[-1]["id"]
content = call("get_viewer_photo", {"id": photo_id})
images = [c for c in content if c.get("type") == "image"]
assert images, f"no image content returned: {content}"
assert images[0]["mimeType"] == "image/png", images[0]
assert images[0]["data"] == PNG_B64, "base64 mismatch"
print(f"get_viewer_photo #{photo_id}: image/png, base64 matches upload")
print("OK: photo pipeline works (viewer → scene-api → scene-mcp → agent)")
