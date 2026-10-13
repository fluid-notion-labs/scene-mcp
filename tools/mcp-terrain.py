#!/usr/bin/env python3
"""Drive the scene-mcp stdio server to fetch real-world terrain into the scene.

Fetches DEM + imagery tiles (scene-geo) and pushes the resulting textured
heightmap to the running scene-api, so the browser viewer shows it live.

Usage: tools/mcp-terrain.py <lat> <lon> [zoom] [samples] [tool] [span_m]
  tool: get_terrain (default, single tile) or get_terrain_area (multi-tile square)
  span_m: patch size in metres for get_terrain_area (e.g. 25000 = 25 km)

Needs the scene-api running (SCENE_API_ADDR, default 8789 here) and
SCENE_API_URL set to its /api/scene for the push:

  SCENE_API_URL=http://127.0.0.1:8789/api/scene \
    tools/mcp-terrain.py -6.589826 105.202520 "" 256 get_terrain_area 25000

Coordinates are lat lon (WGS84 decimal degrees).
"""
import json
import subprocess
import sys
import threading
import time

proc = subprocess.Popen(
    ["./target/debug/scene-mcp"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    text=True, cwd=".",
)

responses = {}


def reader():
    for line in proc.stdout:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if "id" in msg:
            responses[msg["id"]] = msg


t = threading.Thread(target=reader, daemon=True)
t.start()


def send(obj):
    proc.stdin.write(json.dumps(obj) + "\n")
    proc.stdin.flush()


def wait_for(rid, timeout=300):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if rid in responses:
            return responses[rid]
        time.sleep(0.1)
    raise SystemExit(f"timeout waiting for response {rid}")


send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
    "protocolVersion": "2024-11-05", "capabilities": {},
    "clientInfo": {"name": "terrain-test", "version": "0"}}})
wait_for(1)
send({"jsonrpc": "2.0", "method": "notifications/initialized"})

lat, lon = float(sys.argv[1]), float(sys.argv[2])
zoom = int(sys.argv[3]) if len(sys.argv) > 3 and sys.argv[3] else None
samples = int(sys.argv[4]) if len(sys.argv) > 4 and sys.argv[4] else None
tool = sys.argv[5] if len(sys.argv) > 5 and sys.argv[5] else "get_terrain"
span = float(sys.argv[6]) if len(sys.argv) > 6 and sys.argv[6] else 25000.0

args = {"lat": lat, "lon": lon}
if tool == "get_terrain":
    if zoom is not None:
        args["zoom"] = zoom
    if samples is not None:
        args["samples"] = samples
else:
    args["span_m"] = span
    if zoom is not None:
        args["zoom"] = zoom
    if samples is not None:
        args["samples"] = samples

send({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
    "name": tool, "arguments": args}})
result = wait_for(2)
if result.get("error"):
    print("ERROR:", result["error"])
for c in result["result"].get("content", []):
    print(c.get("text", ""))

proc.terminate()
