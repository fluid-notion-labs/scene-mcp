#!/usr/bin/env python3
"""meshtool — scratch mesh processing CLI (trimesh-backed).

Run from the repo with: uv run meshtool.py <cmd> ...   (cwd = this dir)

Commands:
  info <mesh>                      mesh stats: tris, verts, bounds, watertight, texture
  convert <mesh> <out.ply|obj|glb> convert format
  decimate <mesh> <out> --ratio F  quadratic edge collapse to F fraction of faces
  section <mesh> --plane Y --at H  cross-section info at height H
"""
import argparse
import sys

import numpy as np
import trimesh


def cmd_info(args):
    scene = trimesh.load(args.mesh, force="scene")
    geoms = list(scene.geometry.items())
    total_tris = total_verts = 0
    for name, g in geoms:
        t = len(g.faces) if hasattr(g, "faces") else 0
        v = len(g.vertices) if hasattr(g, "vertices") else 0
        total_tris += t
        total_verts += v
        mat = getattr(g, "material", None)
        tex = getattr(mat, "baseColorTexture", None)
        print(f"  {name}: {t:,} tris, {v:,} verts, texture={tex is not None}")
    ext = scene.extents
    print(f"total: {len(geoms)} mesh(es), {total_tris:,} tris, {total_verts:,} verts")
    print(f"extents (x,y,z): {ext[0]:.3f} x {ext[1]:.3f} x {ext[2]:.3f}")
    print(f"bounds min: {np.round(scene.bounds[0], 3)}  max: {np.round(scene.bounds[1], 3)}")


def cmd_convert(args):
    mesh = trimesh.load(args.mesh, force="mesh")
    mesh.export(args.out)
    print(f"wrote {args.out}: {len(mesh.faces):,} tris, {len(mesh.vertices):,} verts")


def cmd_decimate(args):
    mesh = trimesh.load(args.mesh, force="mesh")
    target = max(1, int(len(mesh.faces) * args.ratio))
    print(f"decimating {len(mesh.faces):,} -> {target:,} faces ...")
    simple = mesh.simplify_quadric_decimation(face_count=target)
    simple.export(args.out)
    print(f"wrote {args.out}: {len(simple.faces):,} faces, {len(simple.vertices):,} verts")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="cmd", required=True)
    info = sub.add_parser("info")
    info.add_argument("mesh")
    conv = sub.add_parser("convert")
    conv.add_argument("mesh")
    conv.add_argument("out")
    dec = sub.add_parser("decimate")
    dec.add_argument("mesh")
    dec.add_argument("out")
    dec.add_argument("--ratio", type=float, default=0.1)
    args = p.parse_args()
    {"info": cmd_info, "convert": cmd_convert, "decimate": cmd_decimate}[args.cmd](args)


if __name__ == "__main__":
    main()
