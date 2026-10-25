#!/usr/bin/env python3
"""scenetool — GLB scene surgery utilities (numpy + Pillow only).

The scene-server pipeline (scene-core/scene-gltf) is authoritative for
scene authoring via MCP; these tools do the jobs it doesn't cover yet:
terrain grading, draped image overlays, and raw GLB inspection. They
edit /work/*.glb files directly with correct GLB chunk handling
(12-byte header, 4-byte-aligned JSON/BIN chunks, atomic tmp+rename).

Run from the repo root:  python3 tools/scenetool.py <cmd> ...

Commands:
  info <glb>
      List nodes: scene_id, transform, world AABB (subtree-aware),
      mesh tri counts, images/materials.

  heights <glb> [--node landscape] [--out FILE]
      Dump the terrain height grid as .npy (row 0 = +Z north edge,
      col 0 = +X west edge; y[iz][ix]).

  obb <glb> --node house
      Oriented bounding box in XZ: convex hull of the part's world
      vertices, then minimum-area rectangle over hull edge angles.
      Prints center, yaw (radians), extents, and the 4 corners.

  grade <glb> --node house [--terrain landscape]
      [--footprint aabb|obb]
      [--target bbox-bottom|height:FLOAT] [--clearance F] [--expand M]
      [--band M] [--api URL]
      Flatten the terrain under a part's footprint (world AABB XZ
      expanded by --expand metres) to the part's world bbox bottom
      (minus --clearance, default 0.05) or an explicit height
      (height:-1.2). Smoothstep blend from the plateau out to the
      surrounding terrain over --band metres (default 3). Idempotent.
      --api PUTs the result to the scene server (SSE reload).

  remove <glb> --node NAME [--node NAME2 ...] [--api URL]
      Remove a node and its whole subtree from the scene graph
      (groups, fences, stray parts). Meshes/accessors are left in the
      file as orphans — harmless, the importer walks the scene graph.

  drape <glb> --image IMG --node NAME [--scene-id N] [--offset F]
      [--marker X,Y --m-per-px S] [--crop L,T,R,B] [--grid N,M] [--api URL]
      Create a draped image overlay: a grid mesh hugging the terrain
      (+ --offset, default 0.2) textured with IMG. Georeference the
      image with --marker (pixel of a known world point, taken as the
      scene origin 0,0), --m-per-px (from the source map's scale bar),
      optional --crop to strip map UI. North-up assumed; +X west,
      +Z north. If the node already exists, this re-drapes it in its
      current transform (use after moving/scaling/rotating it).

Notes:
  - Concurrent writers: other sessions and the scene server edit the
    same GLBs. This tool reads fresh and writes atomically, but a save
    from another process can still drop your changes if it started
    before your edit — re-check afterwards.
  - glTF UV convention: v=0 at the TOP of the image.
  - Textures are embedded as JPEG (quality 88).
"""
import argparse
import json
import math
import os
import struct
import sys
import tempfile
import urllib.request

import numpy as np
from PIL import Image


# ---------------------------------------------------------------- GLB I/O

def read_glb(path):
    raw = open(path, "rb").read()
    magic, version, total, json_len, json_type = struct.unpack("<4sIII4s", raw[:20])
    if magic != b"glTF" or json_type != b"JSON":
        sys.exit(f"{path}: not a GLB")
    g = json.loads(raw[20:20 + json_len])
    bin_len, bin_type = struct.unpack("<I4s", raw[20 + json_len:20 + json_len + 8])
    if bin_type != b"BIN\x00" or bin_len != len(raw) - (20 + json_len + 8):
        sys.exit(f"{path}: bad BIN chunk (len {bin_len})")
    return g, raw[20 + json_len + 8:]


def write_glb(path, g, bin_data):
    js = json.dumps(g, separators=(",", ":")).encode()
    while len(js) % 4:
        js += b" "
    bin_data = bytearray(bin_data)
    while len(bin_data) % 4:
        bin_data.append(0)
    total = 12 + 8 + len(js) + 8 + len(bin_data)
    out = (b"glTF" + struct.pack("<III", 2, total, len(js)) + b"JSON" + js
           + struct.pack("<I4s", len(bin_data), b"BIN\x00") + bytes(bin_data))
    assert len(out) == total
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(path) or ".")
    with os.fdopen(fd, "wb") as f:
        f.write(out)
    os.replace(tmp, path)


def positions_of(g, bin_data, prim):
    """(N,3) float32 copy of a primitive's POSITION accessor."""
    pa = g["accessors"][prim["attributes"]["POSITION"]]
    bv = g["bufferViews"][pa["bufferView"]]
    off = bv.get("byteOffset", 0) + pa.get("byteOffset", 0)
    return np.frombuffer(bin_data[off:off + pa["count"] * 12], "<f4").reshape(-1, 3).copy(), pa, off


def write_positions(g, bin_data, pa, off, pos):
    bin_data[off:off + pa["count"] * 12] = pos.astype("<f4").tobytes()
    pa["min"] = [float(pos[:, i].min()) for i in range(3)]
    pa["max"] = [float(pos[:, i].max()) for i in range(3)]


# ------------------------------------------------------------- transforms

def trs_matrix(node):
    t = np.array(node.get("translation", [0, 0, 0]), float)
    x, y, z, w = node.get("rotation", [0, 0, 0, 1])
    s = np.array(node.get("scale", [1, 1, 1]), float)
    rot = np.array([
        [1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
        [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
        [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]])
    return rot @ np.diag(s), t


def parents_map(g):
    parents = {}
    for i, n in enumerate(g["nodes"]):
        for c in n.get("children", []):
            parents[c] = i
    return parents


def world_matrix(g, parents, idx):
    m, t = trs_matrix(g["nodes"][idx])
    while idx in parents:  # walk to root, composing parent-first
        idx = parents[idx]
        pm, pt = trs_matrix(g["nodes"][idx])
        m, t = pm @ m, pm @ t + pt
    return m, t


def world_bbox(g, bin_data, idx):
    """World-space AABB of a node and its whole subtree."""
    parents = parents_map(g)
    m, t = world_matrix(g, parents, idx)
    lo, hi = np.array([np.inf] * 3), np.array([-np.inf] * 3)

    def walk(i, m, t):
        n = g["nodes"][i]
        mm, tt = trs_matrix(n)
        m2, t2 = m @ mm, m @ tt + t
        if "mesh" in n:
            for prim in g["meshes"][n["mesh"]]["primitives"]:
                pa = g["accessors"][prim["attributes"]["POSITION"]]
                lo2, hi2 = np.array(pa["min"]), np.array(pa["max"])
                corners = np.array([[a, b, c] for a in (lo2[0], hi2[0])
                                    for b in (lo2[1], hi2[1])
                                    for c in (lo2[2], hi2[2])])
                wc = corners @ m2.T + t2
                nonlocal lo, hi
                lo = np.minimum(lo, wc.min(0))
                hi = np.maximum(hi, wc.max(0))
        for c in n.get("children", []):
            walk(c, m2, t2)

    walk(idx, np.eye(3), np.zeros(3))
    return lo, hi


def find_node(g, ref):
    """By exact name, or by scene_id with 'sid:N'."""
    if ref.startswith("sid:"):
        sid = int(ref[4:])
        for n in g["nodes"]:
            if (n.get("extras") or {}).get("scene_id") == sid:
                return n
        sys.exit(f"no node with scene_id {sid}")
    hits = [n for n in g["nodes"] if n.get("name") == ref]
    if not hits:
        sys.exit(f"no node named {ref!r}")
    return hits[0]


def subtree_indices(g, root):
    """Node index and all descendant indices."""
    out, stack = [], [root]
    while stack:
        i = stack.pop()
        out.append(i)
        stack.extend(g["nodes"][i].get("children", []))
    return out


def remove_subtrees(g, roots):
    """Drop subtrees from the node list, reindexing the scene graph."""
    drop = set()
    for r in roots:
        drop.update(subtree_indices(g, r))
    remap = {o: n for n, o in enumerate(i for i in range(len(g["nodes"])) if i not in drop)}
    nodes = [n for i, n in enumerate(g["nodes"]) if i not in drop]
    for n in nodes:
        if "children" in n:
            n["children"] = [remap[c] for c in n["children"] if c in remap]
            if not n["children"]:
                del n["children"]
    for s in g.get("scenes", []):
        s["nodes"] = [remap[r] for r in s["nodes"] if r in remap]
    g["nodes"] = nodes
    return len(drop)


def put_scene(url, path):
    data = open(path, "rb").read()
    req = urllib.request.Request(url, data=data,
                                 headers={"Content-Type": "model/gltf-binary"}, method="PUT")
    with urllib.request.urlopen(req) as r:
        print(f"PUT {url}: {r.status}")
    return r.status


# ---------------------------------------------------------------- terrain

def terrain_grid(g, bin_data, node):
    """256x256-ish regular height grid; row 0 = north (+Z), col 0 = west (+X)."""
    pos, pa, _ = positions_of(g, bin_data, g["meshes"][node["mesh"]]["primitives"][0])
    lo, hi = np.array(pa["min"]), np.array(pa["max"])
    nx = round((hi[0] - lo[0]) / np.abs(pos[1, 0] - pos[0, 0])) + 1 if pos[1, 0] != pos[0, 0] else 256
    nz = pa["count"] // nx
    heights = pos[:, 1].reshape(nz, nx)
    return heights, lo, hi, pos


class HeightField:
    """Bilinear sampler over the terrain grid (x=+100 -> col 0)."""

    def __init__(self, heights, lo, hi):
        self.h = heights
        self.x0, self.x1 = lo[0], hi[0]
        self.z0, self.z1 = lo[2], hi[2]

    def at(self, x, z):
        h = self.h
        rows, cols = h.shape
        fx = np.clip((self.x1 - x) / (self.x1 - self.x0) * (cols - 1), 0, cols - 1.001)
        fz = np.clip((self.z1 - z) / (self.z1 - self.z0) * (rows - 1), 0, rows - 1.001)
        i0, j0 = int(fx), int(fz)
        tx, tz = fx - i0, fz - j0
        return (h[j0, i0] * (1 - tx) * (1 - tz) + h[j0, i0 + 1] * tx * (1 - tz)
                + h[j0 + 1, i0] * (1 - tx) * tz + h[j0 + 1, i0 + 1] * tx * tz)


def get_terrain(g, bin_data, args):
    tnode = find_node(g, args.terrain)
    heights, lo, hi, _ = terrain_grid(g, bin_data, tnode)
    return HeightField(heights, lo, hi)


# -------------------------------------------------------------------- obb

def convex_hull_2d(pts):
    """Andrew monotone chain; pts (N,2) -> hull CCW, no collinear points."""
    pts = np.unique(np.round(pts, 2), axis=0)  # 1cm dedupe
    pts = pts[np.lexsort((pts[:, 1], pts[:, 0]))]

    def half(points):
        out = []
        for p in points:
            while len(out) >= 2:
                o, a = out[-2], out[-1]
                if (a[0]-o[0])*(p[1]-o[1]) - (a[1]-o[1])*(p[0]-o[0]) > 0:
                    break
                out.pop()
            out.append(p)
        return out

    lower, upper = half(pts), half(pts[::-1])
    return np.array(lower[:-1] + upper[:-1])


def world_points_xz(g, bin_data, idx):
    """World XZ of every mesh vertex in a subtree, thinned to a 5cm grid."""
    parents = parents_map(g)
    m, t = world_matrix(g, parents, idx)
    out = []

    def walk(i, m, t):
        n = g["nodes"][i]
        mm, tt = trs_matrix(n)
        m2, t2 = m @ mm, m @ tt + t
        if "mesh" in n:
            for prim in g["meshes"][n["mesh"]]["primitives"]:
                pos, _, _ = positions_of(g, bin_data, prim)
                w = pos @ m2.T + t2
                out.append(w[:, [0, 2]])
        for c in n.get("children", []):
            walk(c, m2, t2)

    walk(idx, np.eye(3), np.zeros(3))
    pts = np.concatenate(out)
    return np.unique(np.round(pts * 20) / 20, axis=0)  # 5cm dedupe


def obb_xz(pts):
    """Minimum-area rectangle over a 2D point set: (center, yaw, (ex, ez), corners)."""
    hull = convex_hull_2d(pts)
    best = None
    for i in range(len(hull)):
        a, b = hull[i], hull[(i + 1) % len(hull)]
        yaw = np.arctan2(b[1] - a[1], b[0] - a[0])
        c, s = np.cos(-yaw), np.sin(-yaw)
        r = np.array([[c, -s], [s, c]])
        q = hull @ r.T
        lo, hi = q.min(0), q.max(0)
        area = (hi - lo).prod()
        if best is None or area < best[0]:
            center_r = (lo + hi) / 2
            center = r.T @ center_r  # rotate back
            best = (area, yaw, hi - lo, center)
    _, yaw, ext, center = best
    c, s = np.cos(yaw), np.sin(yaw)
    r = np.array([[c, -s], [s, c]])
    corners = np.array([[-1, -1], [1, -1], [1, 1], [-1, 1]]) * (ext / 2) @ r.T + center
    return center, yaw, tuple(ext), corners


def cmd_obb(args):
    g, bin_data = read_glb(args.glb)
    idx = g["nodes"].index(find_node(g, args.node))
    pts = world_points_xz(g, bin_data, idx)
    center, yaw, ext, corners = obb_xz(pts)
    lo, hi = world_bbox(g, bin_data, idx)
    print(f"{args.node}: {len(pts)} pts, hull-fit OBB (XZ)")
    print(f"  center ({center[0]:.2f}, {center[1]:.2f})  yaw {yaw:.4f} rad ({np.degrees(yaw):.1f} deg)")
    print(f"  extents {ext[0]:.2f} x {ext[1]:.2f} m   height (world y) {lo[1]:.2f}..{hi[1]:.2f}")
    print("  corners:", [f"({c[0]:.2f},{c[1]:.2f})" for c in corners])


# ------------------------------------------------------------------ info

def cmd_info(args):
    g, bin_data = read_glb(args.glb)
    print(f"{args.glb}: {len(g['nodes'])} nodes, {len(g.get('images', []))} images, "
          f"{len(g.get('materials', []))} materials, {len(bin_data):,} bin bytes")
    for i, n in enumerate(g["nodes"]):
        sid = (n.get("extras") or {}).get("scene_id")
        lo, hi = world_bbox(g, bin_data, i)
        size = hi - lo
        tris = "-"
        if "mesh" in n:
            tris = str(sum(g["accessors"][p["indices"]]["count"] // 3
                           for p in g["meshes"][n["mesh"]]["primitives"]))
        print(f"  {i:2d} {n.get('name', '?'):32s} sid={sid} tris={tris:>7s} "
              f"size {size.round(2)} center {((lo + hi) / 2).round(2)}")


def cmd_heights(args):
    g, bin_data = read_glb(args.glb)
    hf = get_terrain(g, bin_data, args)
    if args.out:
        np.save(args.out, hf.h)
        print(f"saved {args.out}: {hf.h.shape}, y {hf.h.min():.3f}..{hf.h.max():.3f}")
    else:
        print(f"grid {hf.h.shape}, y {hf.h.min():.3f}..{hf.h.max():.3f}, "
              f"x {hf.x0}..{hf.x1}, z {hf.z0}..{hf.z1}")


# ----------------------------------------------------------------- grade

def cmd_grade(args):
    g, bin_data = read_glb(args.glb)
    hf = get_terrain(g, bin_data, args)

    idx = next(i for i, n in enumerate(g["nodes"]) if n is find_node(g, args.node))
    lo, hi = world_bbox(g, bin_data, idx)
    if args.target.startswith("height:"):
        plateau = float(args.target.split(":", 1)[1])
    else:  # bbox-bottom
        plateau = lo[1] - args.clearance

    tnode = find_node(g, args.terrain)
    pos, pa, off = positions_of(g, bin_data, g["meshes"][tnode["mesh"]]["primitives"][0])
    x, z = pos[:, 0], pos[:, 2]

    if args.footprint == "obb":
        center, yaw, ext, _ = obb_xz(world_points_xz(g, bin_data, idx))
        ex, ez = ext[0] / 2 + args.expand, ext[1] / 2 + args.expand
        c, s = np.cos(-yaw), np.sin(-yaw)
        lx = c * (x - center[0]) - s * (z - center[1])
        lz = s * (x - center[0]) + c * (z - center[1])
        dx = np.maximum(np.abs(lx) - ex, 0.0)
        dz = np.maximum(np.abs(lz) - ez, 0.0)
        print(f"plateau y={plateau:.3f} over OBB {ext[0]:.2f}x{ext[1]:.2f} m at "
              f"({center[0]:.2f},{center[1]:.2f}) yaw {yaw:.3f} +{args.expand} m "
              f"(part bbox bottom {lo[1]:.3f}), band {args.band} m")
    else:
        # expand the AABB rect, clamped to the terrain
        ex0, ex1 = max(hf.x0, lo[0] - args.expand), min(hf.x1, hi[0] + args.expand)
        ez0, ez1 = max(hf.z0, lo[2] - args.expand), min(hf.z1, hi[2] + args.expand)
        dx = np.maximum(np.maximum(ex0 - x, x - ex1), 0.0)
        dz = np.maximum(np.maximum(ez0 - z, z - ez1), 0.0)
        print(f"plateau y={plateau:.3f} over x {ex0:.2f}..{ex1:.2f} z {ez0:.2f}..{ez1:.2f} "
              f"(part bbox bottom {lo[1]:.3f}), band {args.band} m")
    d = np.hypot(dx, dz)
    t = np.clip(d / args.band, 0, 1)
    s = t * t * (3 - 2 * t)
    new_y = plateau + s * (pos[:, 1] - plateau)
    changed = new_y - pos[:, 1]
    n_changed = int((np.abs(changed) > 1e-4).sum())
    print(f"verts changed: {n_changed}, cut {changed.min():.3f} m, fill +{changed.max():.3f} m")
    if n_changed == 0:
        print("nothing to do")
        return

    bin_data = bytearray(bin_data)
    pos[:, 1] = new_y
    write_positions(g, bin_data, pa, off, pos)
    write_glb(args.glb, g, bytes(bin_data))
    print(f"graded -> {args.glb}")
    if args.api:
        put_scene(args.api, args.glb)


# ---------------------------------------------------------------- remove

def cmd_remove(args):
    g, bin_data = read_glb(args.glb)
    roots = []
    for ref in args.node:
        n = find_node(g, ref)
        roots.append(g["nodes"].index(n))
    removed = remove_subtrees(g, roots)
    write_glb(args.glb, g, bytes(bin_data))
    print(f"removed {removed} nodes -> {args.glb}")
    if args.api:
        put_scene(args.api, args.glb)


# ----------------------------------------------------------------- drape

def cmd_drape(args):
    g, bin_data = read_glb(args.glb)
    hf = get_terrain(g, bin_data, args)
    existing = [n for n in g["nodes"] if n.get("name") == args.node]

    if existing:  # ---- re-drape in current transform
        node = existing[0]
        m, t = world_matrix(g, parents_map(g), g["nodes"].index(node))
        prim = g["meshes"][node["mesh"]]["primitives"][0]
        pos, pa, off = positions_of(g, bin_data, prim)
        world = pos @ m.T + t
        target = np.array([hf.at(xx, zz) + args.offset for xx, zz in zip(world[:, 0], world[:, 2])])
        m11 = m[1, 1]
        if abs(m11) < 1e-6:
            sys.exit("transform too rotated to re-drape (rotation row y ~= 0)")
        rest = m[1, 0] * pos[:, 0] + m[1, 2] * pos[:, 2] + t[1]
        pos[:, 1] = (target - rest) / m11
        bin_data = bytearray(bin_data)
        write_positions(g, bin_data, pa, off, pos)
        write_glb(args.glb, g, bytes(bin_data))
        print(f"re-draped {args.node}: {len(pos)} verts, y {pos[:, 1].min():.2f}..{pos[:, 1].max():.2f}")
        if args.api:
            put_scene(args.api, args.glb)
        return

    # ---- create new overlay
    if not (args.image and args.marker and args.m_per_px):
        sys.exit("creating an overlay needs --image, --marker X,Y and --m-per-px S")
    img = Image.open(args.image).convert("RGB")
    if args.crop:
        img = img.crop(args.crop)
    w_px, h_px = img.size
    mx, my = args.marker
    x_west = mx * args.m_per_px            # +X is west
    x_east = (mx - w_px) * args.m_per_px
    z_north = my * args.m_per_px           # +Z is north
    z_south = (my - h_px) * args.m_per_px
    print(f"overlay {w_px}x{h_px}px = {x_west - x_east:.1f} x {z_north - z_south:.1f} m; "
          f"x {x_east:.2f}..{x_west:.2f} z {z_south:.2f}..{z_north:.2f}")

    cols, rows = args.grid
    verts = np.zeros((rows * cols, 3), "<f4")
    for iy in range(rows):  # 0 = north edge
        z = z_north - (z_north - z_south) * iy / (rows - 1)
        for ix in range(cols):  # 0 = west edge
            x = x_west - (x_west - x_east) * ix / (cols - 1)
            verts[iy * cols + ix] = (x, hf.at(x, z) + args.offset, z)
    uvs = np.array([[ix / (cols - 1), iy / (rows - 1)]  # v=0 at image top
                    for iy in range(rows) for ix in range(cols)], "<f4")
    normals = np.tile([0.0, 1.0, 0.0], (rows * cols, 1)).astype("<f4")
    idx = []
    for iy in range(rows - 1):
        for ix in range(cols - 1):
            a = iy * cols + ix
            idx += [a, a + cols, a + 1, a + 1, a + cols, a + cols + 1]
    indices = np.array(idx, "<u4")

    bio = __import__("io").BytesIO()
    img.save(bio, "JPEG", quality=88)
    jpeg = bio.getvalue()

    bin_data = bytearray(bin_data)

    def add_view(data, target=None):
        while len(bin_data) % 4:
            bin_data.append(0)
        start = len(bin_data)
        bin_data.extend(data)
        v = {"buffer": 0, "byteOffset": start, "byteLength": len(data)}
        if target:
            v["target"] = target
        g["bufferViews"].append(v)
        return len(g["bufferViews"]) - 1

    bv_img = add_view(jpeg)
    bv_pos = add_view(verts.tobytes(), 34962)
    bv_nrm = add_view(normals.tobytes(), 34962)
    bv_uv = add_view(uvs.tobytes(), 34962)
    bv_idx = add_view(indices.tobytes(), 34963)

    g.setdefault("samplers", []).append(
        {"magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497})
    g["images"].append({"bufferView": bv_img, "mimeType": "image/jpeg"})
    g["textures"].append({"sampler": len(g["samplers"]) - 1, "source": len(g["images"]) - 1})
    g["materials"].append({"name": "google-overlay", "doubleSided": True,
                           "pbrMetallicRoughness": {"baseColorTexture": {"index": len(g["textures"]) - 1},
                                                    "metallicFactor": 0.0, "roughnessFactor": 1.0}})

    def accessor(bv, comp, count, kind, mn=None, mx=None):
        a = {"bufferView": bv, "componentType": comp, "count": count, "type": kind}
        if mn is not None:
            a["min"], a["max"] = mn, mx
        g["accessors"].append(a)
        return len(g["accessors"]) - 1

    a_pos = accessor(bv_pos, 5126, len(verts), "VEC3",
                     [float(verts[:, i].min()) for i in range(3)],
                     [float(verts[:, i].max()) for i in range(3)])
    a_nrm = accessor(bv_nrm, 5126, len(normals), "VEC3")
    a_uv = accessor(bv_uv, 5126, len(uvs), "VEC2")
    a_idx = accessor(bv_idx, 5125, len(indices), "SCALAR")

    g["meshes"].append({"name": args.node + "-mesh", "primitives": [{"attributes": {
        "POSITION": a_pos, "NORMAL": a_nrm, "TEXCOORD_0": a_uv},
        "indices": a_idx, "material": len(g["materials"]) - 1}]})
    scene_id = args.scene_id
    if scene_id is None:
        used = [(n.get("extras") or {}).get("scene_id", 0) for n in g["nodes"]]
        scene_id = max(used) + 1000  # leave room for server-allocated ids
    g["nodes"].append({"name": args.node, "mesh": len(g["meshes"]) - 1,
                       "rotation": [0, 0, 0, 1], "scale": [1, 1, 1], "translation": [0, 0, 0],
                       "extras": {"scene_id": scene_id}})
    g["scenes"][0]["nodes"].append(len(g["nodes"]) - 1)
    g["buffers"][0]["byteLength"] = len(bin_data)
    write_glb(args.glb, g, bytes(bin_data))
    print(f"created {args.node} (scene_id {scene_id}): {len(verts)} verts, {len(indices) // 3} tris "
          f"-> {args.glb}")
    if args.api:
        put_scene(args.api, args.glb)


# ------------------------------------------------------------------ main

def main():
    p = argparse.ArgumentParser(description=__doc__.splitlines()[1])
    sub = p.add_subparsers(dest="cmd", required=True)

    sp = sub.add_parser("info", help="list nodes, transforms, world AABBs")
    sp.add_argument("glb")
    sp.set_defaults(func=cmd_info)

    sp = sub.add_parser("obb", help="oriented bounding box (XZ) of a part")
    sp.add_argument("glb")
    sp.add_argument("--node", required=True)
    sp.set_defaults(func=cmd_obb)

    sp = sub.add_parser("heights", help="terrain height grid info/export")
    sp.add_argument("glb")
    sp.add_argument("--node", default="landscape")
    sp.add_argument("--out")
    sp.set_defaults(func=cmd_heights)

    sp = sub.add_parser("grade", help="flatten terrain under a part, blend to surroundings")
    sp.add_argument("glb")
    sp.add_argument("--node", required=True, help="part defining the pad (name or sid:N)")
    sp.add_argument("--terrain", default="landscape")
    sp.add_argument("--footprint", default="aabb", choices=["aabb", "obb"])
    sp.add_argument("--target", default="bbox-bottom", help="bbox-bottom | height:FLOAT")
    sp.add_argument("--clearance", type=float, default=0.05, help="plateau below bbox bottom")
    sp.add_argument("--expand", type=float, default=0.78, help="pad expansion (1 terrain cell)")
    sp.add_argument("--band", type=float, default=3.0, help="blend distance (m)")
    sp.add_argument("--api", help="PUT result to scene server, e.g. http://127.0.0.1:8789/api/scene")
    sp.set_defaults(func=cmd_grade)

    sp = sub.add_parser("remove", help="remove a node and its subtree from the scene")
    sp.add_argument("glb")
    sp.add_argument("--node", action="append", required=True)
    sp.add_argument("--api", help="PUT result to scene server")
    sp.set_defaults(func=cmd_remove)

    sp = sub.add_parser("drape", help="create or re-drape a terrain-hugging image overlay")
    sp.add_argument("glb")
    sp.add_argument("--node", required=True)
    sp.add_argument("--terrain", default="landscape")
    sp.add_argument("--image", help="source image for new overlays")
    sp.add_argument("--marker", help="X,Y pixel of a known world point (scene origin)")
    sp.add_argument("--m-per-px", dest="m_per_px", type=float, help="metres per image pixel")
    sp.add_argument("--crop", help="L,T,R,B crop of the source image (strips map UI)")
    sp.add_argument("--grid", default="70,72", help="overlay grid COLS,ROWS")
    sp.add_argument("--offset", type=float, default=0.2, help="height above terrain")
    sp.add_argument("--scene-id", type=int, help="scene_id for a new node (default max+1000)")
    sp.add_argument("--api", help="PUT result to scene server")
    sp.set_defaults(func=cmd_drape)

    args = p.parse_args()
    if getattr(args, "crop", None):
        args.crop = [int(v) for v in args.crop.split(",")]
    if getattr(args, "marker", None):
        args.marker = [float(v) for v in args.marker.split(",")]
    if getattr(args, "grid", None) and isinstance(args.grid, str):
        args.grid = [int(v) for v in args.grid.split(",")]
    args.func(args)


if __name__ == "__main__":
    main()
