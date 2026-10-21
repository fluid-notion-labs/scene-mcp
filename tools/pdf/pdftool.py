#!/usr/bin/env python3
"""pdftool — extract vector geometry from architectural PDF plans for scene-mcp.

Run from this dir: uv run pdftool.py <cmd> ...   (uv installs pymupdf on demand)

The pipeline: architectural plans (council submissions) contain genuine vector
geometry. Lines carry metadata (stroke width, colour) that separates wall
linework from annotations. Scale is calibrated from live dimension text
matched to its drawn dimension line, giving mm/pt; everything downstream is
real-world millimetres.

Coordinates: plan mm, origin at PDF page top-left, x right, y DOWN (PDF
convention). Rotation/translation to world/terrain happens later, when the
plan is georeferenced.

Commands:
  info <pdf>                       per-page vector stats: drawings, stroke width
                                   classes, live text
  dims <pdf> [--page N]            find live dimension texts, match each to its
                                   drawn dimension line, propose mm/pt
  walls <pdf> --page N [--out walls.json] [--debug debug.png]
                                   extract wall-linework segments as plan-mm
                                   JSON + debug overlay PNG to verify visually
"""
from __future__ import annotations

import argparse
import collections
import json
import math
import re
import statistics
import sys

import pymupdf

# segment: (x1, y1, x2, y2, width, color) in PDF points
Seg = tuple[float, float, float, float, float, str]

TOL_PARALLEL = 0.5      # pt; |dx| or |dy| below this = axis-aligned
DIM_TEXT_RE = re.compile(r"^\d{1,3}(,\d{3})*\.\d{2}$")


# ---------------------------------------------------------------- extraction

def page_segments(page: pymupdf.Page) -> list[Seg]:
    """All straight-line segments on a page, exploded from drawings.

    Rect items contribute their four edges; curves are skipped (plans are
    axis-aligned; the rare quad is annotation).
    """
    segs: list[Seg] = []
    for d in page.get_drawings():
        w = d.get("width") or 0.0
        col = d.get("color")
        cs = "none" if col is None else "(" + ",".join(f"{c:.3f}" for c in col) + ")"
        for it in d["items"]:
            if it[0] == "l":
                p1, p2 = it[1], it[2]
                segs.append((p1.x, p1.y, p2.x, p2.y, w, cs))
            elif it[0] == "re":
                r = it[1]
                segs.extend([
                    (r.x0, r.y0, r.x1, r.y0, w, cs),
                    (r.x1, r.y0, r.x1, r.y1, w, cs),
                    (r.x1, r.y1, r.x0, r.y1, w, cs),
                    (r.x0, r.y1, r.x0, r.y0, w, cs),
                ])
    return segs


def axis_split(segs: list[Seg]) -> tuple[list[Seg], list[Seg], list[Seg]]:
    """Split into (horizontal, vertical, other). Horizontal/vertical are the
    plan-relevant classes; 'other' is usually hatching or leaders."""
    h, v, o = [], [], []
    for s in segs:
        dx, dy = abs(s[2] - s[0]), abs(s[3] - s[1])
        if dy <= TOL_PARALLEL:
            h.append(s)
        elif dx <= TOL_PARALLEL:
            v.append(s)
        else:
            o.append(s)
    return h, v, o


# --------------------------------------------------------------------- info

def cmd_info(args):
    doc = pymupdf.open(args.pdf)
    print(f"{args.pdf}: {len(doc)} pages")
    for i, page in enumerate(doc):
        if args.page is not None and i != args.page:
            continue
        segs = page_segments(page)
        h, v, o = axis_split(segs)
        widths = collections.Counter(round(s[4], 2) for s in segs)
        top = ", ".join(f"{w}:{n}" for w, n in widths.most_common(6))
        words = page.get_text("words")
        dims = [w[4] for w in words if DIM_TEXT_RE.match(w[4])]
        print(f"  page {i + 1} ({page.rect.width:.0f}x{page.rect.height:.0f}pt): "
              f"{len(segs):,} segs (H {len(h)} / V {len(v)} / other {len(o)}), "
              f"{len(words)} words ({len(dims)} dim-like), widths [{top}]")


# ----------------------------------------------------------------- calibrate

def _dim_texts(page: pymupdf.Page) -> list[tuple[float, float, float, bool]]:
    """Live dimension texts -> (value_mm, cx, cy, horizontal_text).

    Matches '11,866.03' style numbers followed by a 'mm' unit word within
    ~50pt (excludes area labels like '59.85 sq m').
    """
    words = page.get_text("words")
    out = []
    for i, (x0, y0, x1, y1, txt, *_ ) in enumerate(words):
        if not DIM_TEXT_RE.match(txt):
            continue
        val = float(txt.replace(",", ""))
        cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
        if not any(w[4] == "mm" and
                   abs((w[0] + w[2]) / 2 - cx) < 50 and
                   abs((w[1] + w[3]) / 2 - cy) < 50
                   for w in words):
            continue
        horizontal = (x1 - x0) > (y1 - y0)
        out.append((val, cx, cy, horizontal))
    return out


def _arrowhead_count(seg: Seg, segs: list[Seg]) -> int:
    """Count line ends of `seg` that have an arrowhead: a short (~4-14pt)
    segment starting within 2pt of the end and diverging at roughly 45°.
    Dimension lines in these plans always carry arrowheads; wall lines don't."""
    x1, y1, x2, y2 = seg[:4]
    dx, dy = x2 - x1, y2 - y1
    L = math.hypot(dx, dy)
    if L == 0:
        return 0
    ux, uy = dx / L, dy / L
    ends = 0
    for ex, ey, dxx, dyy in ((x1, y1, ux, uy), (x2, y2, -ux, -uy)):
        found = False
        for s in segs:
            if s is seg:
                continue
            sl = math.hypot(s[2] - s[0], s[3] - s[1])
            if not 3 < sl < 16:
                continue
            # either endpoint of the short segment near our end
            for px, py in ((s[0], s[1]), (s[2], s[3])):
                if math.hypot(px - ex, py - ey) > 2.5:
                    continue
                # short segment must NOT be collinear with us
                pl = math.hypot(s[2] - s[0], s[3] - s[1])
                pu = ((s[2] - s[0]) / pl, (s[3] - s[1]) / pl)
                if abs(abs(pu[0] * ux + pu[1] * uy) - 1) < 0.05:
                    continue  # collinear = a butt joint, not an arrowhead
                found = True
                break
            if found:
                break
        if found:
            ends += 1
    return ends


def _match_dim_line(segs: list[Seg], val: float, cx: float, cy: float,
                    horizontal: bool) -> tuple[float, Seg] | None:
    """Find the drawn dimension line for a live dim text.

    Candidates: axis-aligned segments within 40pt of the text centre that
    overlap it and are >= 50pt. Preference: (1) arrowheads at both ends
    (definitive dimension lines), (2) longest. Matching twice-drawn lines is
    harmless (same geometry).
    """
    cands: list[tuple[float, float, Seg]] = []  # (length, dist, seg)
    for s in segs:
        x1, y1, x2, y2 = s[:4]
        if horizontal:
            if abs(y1 - cy) > 40 or abs(y2 - cy) > 40 or abs(y1 - y2) > 1:
                continue
            length = abs(x2 - x1)
            dist = abs((y1 + y2) / 2 - cy)
            if length < 50 or max(x1, x2) < cx - 20 or min(x1, x2) > cx + 20:
                continue
        else:
            if abs(x1 - cx) > 40 or abs(x2 - cx) > 40 or abs(x1 - x2) > 1:
                continue
            length = abs(y2 - y1)
            dist = abs((x1 + x2) / 2 - cx)
            if length < 50 or max(y1, y2) < cy - 20 or min(y1, y2) > cy + 20:
                continue
        axial = abs((x1 + x2) / 2 - cx) if horizontal else abs((y1 + y2) / 2 - cy)
        cands.append((length, dist, axial, s))
    if not cands:
        return None
    # prefer: text at the line's midpoint (dimension labels are centred on
    # their line — the strongest signal), then perpendicular distance, then
    # arrowheads, then length. Nested dimension lines make longer-but-farther
    # lines a real trap.
    def rank(item):
        length, dist, axial, s = item
        return (round(axial, 1), round(dist, 1), -_arrowhead_count(s, segs), -length)
    cands.sort(key=rank)
    length, dist, axial, s = cands[0]
    return length, s


def cmd_dims(args):
    doc = pymupdf.open(args.pdf)
    page = doc[args.page - 1] if args.page else doc[1]
    segs = page_segments(page)
    texts = _dim_texts(page)
    if not texts:
        print("no live dimension texts found on this page")
        return
    ratios = []
    print(f"page {args.page or 2}: {len(texts)} live dim text(s)")
    for val, cx, cy, horiz in texts:
        m = _match_dim_line(segs, val, cx, cy, horiz)
        if m is None:
            print(f"  {val:>12,.2f} mm at ({cx:.0f},{cy:.0f}): NO matching line")
            continue
        length, seg = m
        ratio = val / length
        ratios.append(ratio)
        print(f"  {val:>12,.2f} mm  ->  {length:8.2f}pt  {ratio:7.4f} mm/pt  "
              f"line ({seg[0]:.1f},{seg[1]:.1f})-({seg[2]:.1f},{seg[3]:.1f})")
    if len(ratios) > 1 and max(ratios) / min(ratios) > 1.05:
        # estimates disagree: a match grabbed a neighbouring dimension line.
        # Vote by roundness — the true scale maps wall lengths to round mm.
        black = [s for s in segs if s[5] == "(0.000,0.000,0.000)"]
        widths = collections.Counter(round(s[4], 2) for s in black)
        wc = widths.most_common(1)[0][0]
        lens = [abs(s[2] - s[0]) or abs(s[3] - s[1]) for s in black
                if round(s[4], 2) == wc]
        lens = [l for l in lens if l > 10]
        def roundness(r):
            hits = sum(1 for l in lens
                       if abs(l * r / 100 - round(l * r / 100)) < 0.02)
            return hits
        best = max(ratios, key=roundness)
        print(f"  estimates disagree; roundness vote -> {best:.4f} mm/pt")
        ratios = [best]
    if ratios:
        med = statistics.median(ratios)
        print(f"  proposed scale: {med:.4f} mm/pt "
              f"({med * 72 / 1000:.4f} m/inch; spread {min(ratios):.4f}-{max(ratios):.4f})")
        # sanity: 1 pt = 0.352777... mm paper; mm/pt = 352.777 / paper_scale
        paper = 352.7778 / med
        print(f"  (= 1:{paper:.2f} at 100% print scale)")


# -------------------------------------------------------------------- walls

def _merge_collinear(segs: list[Seg], axis: str) -> list[Seg]:
    """Merge overlapping/touching segments on the same line (perpendicular
    coordinate within tol). Gaps are preserved — door openings are real gaps.

    Input/Output segments are (x1,y1,x2,y2) axis-aligned; width/colour dropped.
    """
    tol = 1.0  # pt
    if axis == "h":
        norm = sorted(segs, key=lambda s: (round(s[1] / tol), s[0]))
    else:
        norm = sorted(segs, key=lambda s: (round(s[0] / tol), s[1]))
    merged: list[list[float]] = []
    for s in norm:
        if axis == "h":
            y, a, b = s[1], min(s[0], s[2]), max(s[0], s[2])
            if merged and abs(merged[-1][1] - y) <= tol and a <= merged[-1][2] + 0.01:
                merged[-1][2] = max(merged[-1][2], b)
                merged[-1][1] = (merged[-1][1] + y) / 2
            else:
                merged.append([a, y, b, y])
        else:
            x, a, b = s[0], min(s[1], s[3]), max(s[1], s[3])
            if merged and abs(merged[-1][0] - x) <= tol and a <= merged[-1][2] + 0.01:
                merged[-1][2] = max(merged[-1][2], b)
                merged[-1][0] = (merged[-1][0] + x) / 2
            else:
                merged.append([x, a, x, b])
    return [(m[0], m[1], m[2], m[3]) for m in merged]


def _mean_connectivity(segs: list[tuple]) -> float:
    """Mean fraction of segment endpoints that land on another segment (L- or
    T-junction): endpoint within 2pt of another segment's body (perpendicular
    distance, inside its span). Wall linework is a connected lattice and
    scores high; witness lines, leaders and hatch strokes dangle and score
    low."""
    total = touches = 0
    for i, s in enumerate(segs):
        for px, py in ((s[0], s[1]), (s[2], s[3])):
            total += 1
            for j, t in enumerate(segs):
                if j == i:
                    continue
                tx1, ty1, tx2, ty2 = t[:4]
                if abs(tx2 - tx1) < 0.01:  # vertical target
                    if (abs(px - tx1) <= 2.0 and
                            min(ty1, ty2) - 2.0 <= py <= max(ty1, ty2) + 2.0):
                        break
                else:                       # horizontal target
                    if (abs(py - ty1) <= 2.0 and
                            min(tx1, tx2) - 2.0 <= px <= max(tx1, tx2) + 2.0):
                        break
            else:
                continue
            touches += 1
    return touches / total if total else 0.0


def cmd_walls(args):
    doc = pymupdf.open(args.pdf)
    page = doc[args.page - 1]
    segs = page_segments(page)
    h, v, o = axis_split(segs)

    # stroke-width class selection: auto = highest mean endpoint-connectivity
    # among classes with enough long segments. Wall linework forms closed
    # orthogonal loops (both ends of most segments meet other segments);
    # dimension witness lines, leaders and hatching dangle.
    if args.width is None:
        widths = sorted({round(s[4], 2) for s in h + v if s[5] == "(0.000,0.000,0.000)"})
        scores: dict[float, tuple[int, float]] = {}
        for w in widths:
            cls = [s for s in h + v
                   if abs(s[4] - w) < 0.02 and s[5] == "(0.000,0.000,0.000)"]
            merged = _merge_collinear(cls, "h") + _merge_collinear(cls, "v")
            long_segs = [s for s in merged
                         if math.hypot(s[2] - s[0], s[3] - s[1]) >= 600 / 35.2778]
            if len(long_segs) < 30:
                continue  # tiny classes (title-block borders etc.) overfit
            conn = _mean_connectivity(long_segs)
            scores[w] = (len(long_segs), conn)
        if not scores:
            sys.exit("no black axis-aligned strokes found")
        args.width = max(scores, key=lambda w: (scores[w][1], scores[w][0]))
        print(f"auto stroke width: {args.width}pt "
              f"({ {k: (n, round(c, 2)) for k, (n, c) in sorted(scores.items())} })")

    want_w, want_c = args.width, "(0.000,0.000,0.000)"
    pick = [s for s in h + v
            if abs(s[4] - want_w) < 0.02 and s[5] == want_c]

    merged_h = _merge_collinear(pick, "h")
    merged_v = _merge_collinear(pick, "v")
    all_merged = merged_h + merged_v

    # scale: --mm-per-pt > --scale (declared drawing scale, authoritative when
    # the PDF page is the declared paper size) > matched dim lines
    mm_per_pt = args.mm_per_pt
    if mm_per_pt is None and args.scale:
        mm_per_pt = args.scale * 25.4 / 72  # 1pt = 25.4/72 mm paper × scale
        print(f"scale: {mm_per_pt:.4f} mm/pt (from declared 1:{args.scale:g})")
    if mm_per_pt is None:
        texts = _dim_texts(page)
        ratios = []
        for val, cx, cy, horiz in texts:
            m = _match_dim_line(segs, val, cx, cy, horiz)
            if m:
                ratios.append(val / m[0])
        if not ratios:
            sys.exit("no scale found: pass --scale or --mm-per-pt (see `dims`)")
        mm_per_pt = statistics.median(ratios)
        print(f"scale: {mm_per_pt:.4f} mm/pt (from {len(ratios)} matched dim(s); "
              f"estimates: {[round(r, 4) for r in ratios]})")

    min_len = args.min_len_mm / mm_per_pt
    kept = [s for s in all_merged
            if math.hypot(s[2] - s[0], s[3] - s[1]) >= min_len]
    dropped = len(all_merged) - len(kept)
    print(f"wall linework: {len(kept)} segments "
          f"(dropped {dropped} shorter than {args.min_len_mm} mm)")

    walls = [{"a": [round(s[0] * mm_per_pt, 1), round(s[1] * mm_per_pt, 1)],
              "b": [round(s[2] * mm_per_pt, 1), round(s[3] * mm_per_pt, 1)]}
             for s in kept]
    out = {
        "pdf": args.pdf,
        "page": args.page,
        "mm_per_pt": round(mm_per_pt, 4),
        "stroke_width_pt": want_w,
        "coords": "plan mm, page top-left origin, y down",
        "count": len(walls),
        "walls": walls,
    }
    if args.out:
        with open(args.out, "w") as f:
            json.dump(out, f, indent=1)
        print(f"wrote {args.out}")
    if args.debug:
        _debug_png(doc, page, kept, args.debug, mm_per_pt)
        print(f"wrote {args.debug}")


def _debug_png(doc, page, segs, path, mm_per_pt):
    """Render the page and overlay extracted wall segments in red."""
    zoom = 1200 / page.rect.width
    pix = page.get_pixmap(matrix=pymupdf.Matrix(zoom, zoom), colorspace=pymupdf.csGRAY)
    img = pix  # keep handle; draw with PIL on top
    from PIL import Image, ImageDraw
    pil = Image.frombytes("L", (pix.width, pix.height), pix.samples).convert("RGB")
    dr = ImageDraw.Draw(pil)
    for s in segs:
        a = (s[0] * zoom, s[1] * zoom)
        b = (s[2] * zoom, s[3] * zoom)
        dr.line([a, b], fill=(255, 0, 0), width=2)
    pil.save(path)


def main():
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)

    info = sub.add_parser("info", help="per-page vector stats")
    info.add_argument("pdf")
    info.add_argument("--page", type=int, default=None)

    dims = sub.add_parser("dims", help="calibrate scale from live dimension text")
    dims.add_argument("pdf")
    dims.add_argument("--page", type=int, default=2)

    walls = sub.add_parser("walls", help="extract wall linework")
    walls.add_argument("pdf")
    walls.add_argument("--page", type=int, default=2)
    walls.add_argument("--width", type=float, default=None,
                       help="stroke width class in pt (default: auto)")
    walls.add_argument("--scale", type=float, default=None,
                       help="declared drawing scale 1:N, e.g. 100 (authoritative "
                            "when the PDF page is the declared paper size)")
    walls.add_argument("--mm-per-pt", type=float, default=None)
    walls.add_argument("--min-len-mm", type=float, default=300)
    walls.add_argument("--out", default=None)
    walls.add_argument("--debug", default=None)

    args = p.parse_args()
    {"info": cmd_info, "dims": cmd_dims, "walls": cmd_walls}[args.cmd](args)


if __name__ == "__main__":
    main()
