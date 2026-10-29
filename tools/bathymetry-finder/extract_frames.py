#!/usr/bin/env python3
"""bathymetry-finder: extract per-frame ascii + color grids from video frame dumps.

Source frames: /tmp/np-frames/*.jpg (1280x720 dumps from
https://www.youtube.com/watch?v=GCliBiTBKGc — "CHARGER # NORTH POINT 2022",
Charger Media edit, shore cam at North Point, Gracetown WA -33.859 114.985).

Groups:
  video     f001..f052, 4 s intervals over the Charger edit
  clip-<t>  10 s clips at 5 fps (0.2 s steps) starting at t seconds of the
            video, extracted with ffmpeg from /tmp/np-src.mp4 into
            /tmp/np-clips/clip-<t>-NN.jpg (see bathy_clips.sh). Each clip is
            its own timeline: t = start + (n-1) * 0.2.

Output: work/northpoint/frames.json — per frame, ascii ramp rows (luminance)
and hex RGB color rows on a 96x54 grid. The viewer at
/work/northpoint/bathymetry-finder.html steps through these, projected over
the landscape (see fetch_terrain.py).

Ramp: " .:-=+*#%@" (dark -> bright), 10 bins on luminance
      0.3r + 0.6g + 0.1b (same weights as filter2.py).
"""
import json
import os
import sys
from PIL import Image

SRC_DIR = sys.argv[1] if len(sys.argv) > 1 else "/tmp/np-frames"
OUT = sys.argv[2] if len(sys.argv) > 2 else "work/northpoint/frames.json"
COLS, ROWS = 96, 54
RAMP = " .:-=+*#%@"

VIDEO_START_S = 0.0
VIDEO_STEP_S = 4.0
CLIP_STEP_S = 0.2
CLIP_DIRS = ["/tmp/np-clips"]


def grid(path):
    img = Image.open(path).convert("RGB").resize((COLS, ROWS), Image.Resampling.LANCZOS)
    px = img.load()
    ascii_rows, hex_rows = [], []
    for y in range(ROWS):
        a, h = [], []
        for x in range(COLS):
            r, g, b = px[x, y]
            lum = 0.3 * r + 0.6 * g + 0.1 * b
            a.append(RAMP[min(9, int(lum * len(RAMP) / 256))])
            h.append("%02x%02x%02x" % (r, g, b))
        ascii_rows.append("".join(a))
        hex_rows.append("".join(h))
    return ascii_rows, hex_rows


def main():
    names = []
    for d in [SRC_DIR] + CLIP_DIRS:
        if os.path.isdir(d):
            names.extend(os.path.join(d, n) for n in sorted(os.listdir(d)) if n.endswith(".jpg"))
    # Collect frames from the base dump dir plus all clip dirs.
    entries = []
    for d in [SRC_DIR] + CLIP_DIRS:
        if os.path.isdir(d):
            entries.extend((d, n) for n in sorted(os.listdir(d)) if n.endswith(".jpg"))
    groups = {}
    for _, n in entries:
        stem = n[:-4]
        if stem.startswith("clip-"):
            base, seq = stem.rsplit("-", 1)
            start = float(base.split("-")[1])
            groups.setdefault(base, []).append(
                {"id": stem, "t": round(start + (int(seq) - 1) * CLIP_STEP_S, 2),
                 "seq": int(seq)}
            )
        elif stem.startswith("f") and stem[1:].isdigit():
            seq = int(stem[1:])
            groups.setdefault("video", []).append(
                {"id": stem, "t": VIDEO_START_S + (seq - 1) * VIDEO_STEP_S, "seq": seq}
            )

    out_groups = []
    gnames = ["video"] + sorted(g for g in groups if g.startswith("clip-"))
    for gname in gnames:
        frames = groups.get(gname)
        if not frames:
            continue
        src_dir = SRC_DIR if gname == "video" else "/tmp/np-clips"
        for fr in frames:
            fr["ascii"], fr["rows"] = grid(os.path.join(src_dir, fr["id"] + ".jpg"))
        step = VIDEO_STEP_S if gname == "video" else CLIP_STEP_S
        out_groups.append(
            {
                "name": gname,
                "step_s": step,
                "timeline": "edit" if gname == "video" else "video",
                "frames": frames,
            }
        )

    doc = {
        "ramp": RAMP,
        "grid": {"cols": COLS, "rows": ROWS},
        "source": "GCliBiTBKGc CHARGER # NORTH POINT 2022 (Charger Media), shore cam",
        "spot": {"name": "North Point, Gracetown WA", "lat": -33.859, "lon": 114.985},
        "groups": out_groups,
    }
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w") as f:
        json.dump(doc, f, separators=(",", ":"))
    total = sum(len(g["frames"]) for g in out_groups)
    print(f"wrote {OUT}: {total} frames across {len(out_groups)} groups, {os.path.getsize(OUT)/1e6:.1f} MB")


if __name__ == "__main__":
    main()
