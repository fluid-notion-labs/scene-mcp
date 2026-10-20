#!/usr/bin/env python3
"""walls_to_glb — place extracted plan walls into scene coordinates as a GLB.

Takes a walls JSON from pdftool.py (plan-mm, page top-left origin, y down),
maps it into the scene ground plane, extrudes each segment as a box, and
sits each box on the terrain sampled from the project GLB.

Mapping (inferred, rotation unresolved — see context quedjinup-house):
  scene_x = cx - (plan_y - y_c)/1000      # plan north -> scene west
  scene_z = cz + (plan_x - x_c)/1000      # plan east  -> scene north
(cx, cz) = target centre, (x_c, y_c) = plan bbox centre.

Run from the repo root:
  cd tools/pdf && uv run --with trimesh,numpy walls_to_glb.py <walls.json> <terrain.glb> \
      <out.glb> --cx -2904.0 --cz 2082.2 [--thickness 0.09] [--height 2.7] [--paint]
"""
from __future__ import annotations

import argparse
import json
import math
import sys

import numpy as np
import trimesh

LIGHT_BLUE = (0.678, 0.847, 0.898)   # light blue
OFF_WHITE = (0.980, 0.976, 0.965)    # off white


def painted_box(center, size, centroid):
    """Axis-aligned box as 12 independent triangles (unshared vertices) with
    per-face vertex colors: faces pointing away from the building centroid are
    light blue (outside), the rest off-white (inside). Top/bottom off-white."""
    cx, cy, cz = center
    sx, sy, sz = size
    hx, hy, hz = sx / 2, sy / 2, sz / 2
    v = np.array([[cx - hx, cy - hy, cz - hz], [cx + hx, cy - hy, cz - hz],
                  [cx + hx, cy + hy, cz - hz], [cx - hx, cy + hy, cz - hz],
                  [cx - hx, cy - hy, cz + hz], [cx + hx, cy - hy, cz + hz],
                  [cx + hx, cy + hy, cz + hz], [cx - hx, cy + hy, cz + hz]])
    faces = [(0, 2, 1, (0, 0, -1)), (0, 3, 2, (0, 0, -1)),   # -z
             (4, 5, 6, (0, 0, 1)), (4, 6, 7, (0, 0, 1)),     # +z
             (0, 1, 5, (0, -1, 0)), (0, 5, 4, (0, -1, 0)),   # bottom
             (3, 7, 6, (0, 1, 0)), (3, 6, 2, (0, 1, 0)),     # top
             (0, 4, 7, (-1, 0, 0)), (0, 7, 3, (-1, 0, 0)),   # -x
             (1, 2, 6, (1, 0, 0)), (1, 6, 5, (1, 0, 0))]     # +x
    verts, cols, tris = [], [], []
    for a, b, c, n in faces:
        n = np.array(n, float)
        fc = (v[a] + v[b] + v[c]) / 3
        color = LIGHT_BLUE if float(n @ np.append(fc[:2] - centroid, 0)) > 0 else OFF_WHITE
        base = len(verts)
        verts += [v[a], v[b], v[c]]
        cols += [color] * 3
        tris.append((base, base + 1, base + 2))
    m = trimesh.Trimesh(vertices=np.array(verts),
                        faces=np.array(tris), process=False)
    m.visual.vertex_colors = np.array(
        [[int(c[0] * 255), int(c[1] * 255), int(c[2] * 255), 255] for c in cols],
        dtype=np.uint8)
    return m


def load_scene_meshes(path: str) -> trimesh.Trimesh:
    """Concatenate all geometries of a GLB scene with their node transforms."""
    scene = trimesh.load(path, force="scene")
    parts = []
    for name, geom in scene.geometry.items():
        g = geom.copy()
        try:
            g.apply_transform(scene.graph.get(name))
        except Exception:
            pass
        parts.append(g)
    if not parts:
        sys.exit(f"no geometry in {path}")
    return trimesh.util.concatenate(parts)


def terrain_height(mesh: trimesh.Trimesh, x: float, z: float) -> float:
    """Raycast straight down at (x, z); return highest hit y, else 0."""
    origins = np.array([[x, 1000.0, z], [x, -1000.0, z]])
    directions = np.array([[0, -1, 0], [0, 1, 0]])
    locs, _, _ = trimesh.ray.ray_pyembree.ray_triangle_id if False else (None, None, None)
    # trimesh ray API differs across versions; use the simple intersect_location
    try:
        hits = mesh.ray.intersects_location(origins, directions)
    except Exception:
        hits = []
    ys = [h[1] for h in hits[0]] if len(hits) and len(hits[0]) else [0.0]
    return max(ys)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("walls")
    p.add_argument("terrain")
    p.add_argument("out")
    p.add_argument("--cx", type=float, required=True, help="scene x of plan centre")
    p.add_argument("--cz", type=float, required=True, help="scene z of plan centre")
    p.add_argument("--thickness", type=float, default=0.09)
    p.add_argument("--height", type=float, default=2.7)
    p.add_argument("--embed", type=float, default=0.1,
                   help="sink wall base this far into terrain")
    p.add_argument("--paint", action="store_true",
                   help="two-tone vertex colors: light blue outside, off-white inside")
    p.add_argument("--filter-bbox", default=None,
                   help="plan-mm bbox X0,Y0,X1,Y1; keep segments with midpoint inside")
    args = p.parse_args()

    data = json.load(open(args.walls))
    ws = data["walls"]
    if args.filter_bbox:
        x0, y0, x1, y1 = (float(v) for v in args.filter_bbox.split(","))
        ws = [w for w in ws
              if x0 <= (w["a"][0] + w["b"][0]) / 2 <= x1
              and y0 <= (w["a"][1] + w["b"][1]) / 2 <= y1]
        print(f"bbox filter: {len(ws)} segments kept")

    xs = [c for w in ws for c in (w["a"][0], w["b"][0])]
    ys = [c for w in ws for c in (w["a"][1], w["b"][1])]
    xc, yc = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
    print(f"plan centre ({xc:.0f}, {yc:.0f}) mm -> scene ({args.cx}, {args.cz})")

    terrain = load_scene_meshes(args.terrain)

    # building centroid in scene coords (mean of wall midpoints)
    pts = []
    for w in ws:
        ax, az = args.cx - (w['a'][1] - yc) / 1000.0, args.cz + (w['a'][0] - xc) / 1000.0
        bx, bz = args.cx - (w['b'][1] - yc) / 1000.0, args.cz + (w['b'][0] - xc) / 1000.0
        pts.append(((ax + bx) / 2, (az + bz) / 2))
    centroid = np.array([sum(p[0] for p in pts) / len(pts),
                         sum(p[1] for p in pts) / len(pts)])
    print(f"building centroid in scene: ({centroid[0]:.1f}, {centroid[1]:.1f})")

    boxes = []
    for i, w in enumerate(ws):
        # plan mm -> scene m endpoints
        def m(pt):
            return (args.cx - (pt[1] - yc) / 1000.0,
                    args.cz + (pt[0] - xc) / 1000.0)
        (ax, az), (bx, bz) = m(w["a"]), m(w["b"])
        dx, dz = bx - ax, bz - az
        length = math.hypot(dx, dz)
        if length < 0.2:
            continue
        midx, midz = (ax + bx) / 2, (az + bz) / 2
        base = terrain_height(terrain, midx, midz) - args.embed
        if abs(dx) >= abs(dz):   # wall runs along x
            size = (length, args.height, args.thickness)
        else:                    # wall runs along z
            size = (args.thickness, args.height, length)
        center = (midx, base + args.height / 2, midz)
        if args.paint:
            boxes.append(painted_box(center, size, centroid))
        else:
            box = trimesh.creation.box(bounds=[[0, 0, 0], [size[0], size[1], size[2]]])
            box.apply_translation([midx - size[0] / 2, base, midz - size[2] / 2])
            boxes.append(box)
    print(f"{len(boxes)} wall boxes")

    out = trimesh.util.concatenate(boxes)
    out.export(args.out)
    print(f"wrote {args.out}: bounds {np.round(out.bounds, 1).tolist()}")


if __name__ == "__main__":
    main()
