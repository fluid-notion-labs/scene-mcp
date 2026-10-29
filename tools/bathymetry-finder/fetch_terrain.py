#!/usr/bin/env python3
"""bathymetry-finder: fetch terrain (DEM + imagery) for the North Point AOI.

Bakes two artifacts for the viewer at /work/northpoint/bathymetry-finder.html:

  work/northpoint/terrain.json  height grid (terrarium DEM; includes ETOPO1
                                bathymetry offshore, so the seafloor is real
                                but coarse ~1-2 km effective resolution)
  work/northpoint/terrain.jpg   Esri World Imagery texture for the same AOI

Runs outside the browser because the terrarium S3 bucket sends no CORS
headers (Esri does). No API keys needed.

AOI: centered on North Point surf break, Gracetown WA (-33.859, 114.985),
2400 m E-W x 1600 m N-S. Height grid row 0 = north edge, col 0 = west edge.
Viewer axes: x = east, y = up, z = south (north at -z).
"""
import io
import json
import math
import os
import sys
import time

import requests
from PIL import Image

CENTER = (-33.859, 114.985)
EW_M, NS_M = 2400.0, 1600.0
NX, NY = 256, 176
DEM_Z = 14
IMG_Z = 16
OUT_DIR = sys.argv[1] if len(sys.argv) > 1 else "work/northpoint"

DEM_URL = "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png"
IMG_URL = ("https://server.arcgisonline.com/ArcGIS/rest/services/"
           "World_Imagery/MapServer/tile/{z}/{y}/{x}")
HEADERS = {"User-Agent": "scene-mcp bathymetry-finder/0 (local research tool)"}
DEM_ATTR = "Terrain: Mapzen/AWS Terrain Tiles (terrarium, ETOPO1 bathymetry)"
IMG_ATTR = "Imagery: Esri World Imagery"

M_PER_DEG_LAT = 110574.0


def lon2x(lon, z):
    return (lon + 180.0) / 360.0 * (1 << z)


def lat2y(lat, z):
    r = math.radians(lat)
    return (1 - math.log(math.tan(r) + 1 / math.cos(r)) / math.pi) / 2 * (1 << z)


def m_per_deg_lon(lat):
    return M_PER_DEG_LAT * math.cos(math.radians(lat))


def fetch(url, tries=3):
    for i in range(tries):
        try:
            r = requests.get(url, headers=HEADERS, timeout=30)
            if r.status_code == 200:
                return r.content
            print(f"  HTTP {r.status_code} {url}", file=sys.stderr)
        except Exception as e:
            print(f"  {e} {url}", file=sys.stderr)
        time.sleep(1.5 * (i + 1))
    return None


def stitch(url_tpl, z, x0, x1, y0, y1, mode):
    """Fetch tiles [x0..x1]x[y0..y1], return (full_image, px_per_tile)."""
    n = 256
    W, H = (x1 - x0 + 1) * n, (y1 - y0 + 1) * n
    if mode == "dem":
        full = Image.new("RGB", (W, H))
    else:
        full = Image.new("RGB", (W, H), (30, 60, 90))
    for ty in range(y0, y1 + 1):
        for tx in range(x0, x1 + 1):
            data = fetch(url_tpl.format(z=z, x=tx, y=ty))
            if data is None:
                raise SystemExit(f"tile fetch failed: z{z} x{tx} y{ty}")
            tile = Image.open(io.BytesIO(data)).convert("RGB")
            full.paste(tile, ((tx - x0) * n, (ty - y0) * n))
            print(f"  tile z{z} x{tx} y{ty} ok")
    return full, n


def main():
    lat0, lon0 = CENTER
    lon_w = lon0 - (EW_M / 2) / m_per_deg_lon(lat0)
    lon_e = lon0 + (EW_M / 2) / m_per_deg_lon(lat0)
    lat_n = lat0 + (NS_M / 2) / M_PER_DEG_LAT
    lat_s = lat0 - (NS_M / 2) / M_PER_DEG_LAT

    os.makedirs(OUT_DIR, exist_ok=True)

    # --- DEM ---
    z = DEM_Z
    tx0, tx1 = int(lon2x(lon_w, z)), int(lon2x(lon_e, z))
    ty0, ty1 = int(lat2y(lat_n, z)), int(lat2y(lat_s, z))
    print(f"DEM z{z}: tiles x{tx0}..{tx1} y{ty0}..{ty1}")
    dem, n = stitch(DEM_URL, z, tx0, tx1, ty0, ty1, "dem")

    # Dem image pixel -> world: pixel (px,py) in the stitched image.
    gx0, gy0 = lon2x(lon_w, z) * n - tx0 * n, lat2y(lat_n, z) * n - ty0 * n
    gx1, gy1 = lon2x(lon_e, z) * n - tx0 * n, lat2y(lat_s, z) * n - ty0 * n
    px = dem.load()
    heights = []
    for r in range(NY):
        py = gy0 + (gy1 - gy0) * r / (NY - 1)
        row = []
        for c in range(NX):
            gx = gx0 + (gx1 - gx0) * c / (NX - 1)
            p = px[min(int(gx), dem.width - 1), min(int(py), dem.height - 1)]
            elev = (p[0] * 256 + p[1] + p[2] / 256) - 32768
            row.append(round(elev, 1))
        heights.append(row)
    deep = min(min(r) for r in heights)
    high = max(max(r) for r in heights)
    print(f"heights: {deep} .. {high} m")

    with open(os.path.join(OUT_DIR, "terrain.json"), "w") as f:
        json.dump(
            {
                "grid": {"nx": NX, "ny": NY},
                "extent": {
                    "lat_n": round(lat_n, 6), "lat_s": round(lat_s, 6),
                    "lon_w": round(lon_w, 6), "lon_e": round(lon_e, 6),
                    "ew_m": EW_M, "ns_m": NS_M,
                },
                "heights": heights,  # [row=north->south][col=west->east], metres
                "axes": "x=east y=up z=south; origin NW corner",
                "attribution": [DEM_ATTR, IMG_ATTR],
            },
            f,
            separators=(",", ":"),
        )
    print(f"wrote {OUT_DIR}/terrain.json")

    # --- Imagery ---
    z = IMG_Z
    tx0, tx1 = int(lon2x(lon_w, z)), int(lon2x(lon_e, z))
    ty0, ty1 = int(lat2y(lat_n, z)), int(lat2y(lat_s, z))
    print(f"Imagery z{z}: tiles x{tx0}..{tx1} y{ty0}..{ty1} ({(tx1-tx0+1)*(ty1-ty0+1)} tiles)")
    img, n = stitch(IMG_URL, z, tx0, tx1, ty0, ty1, "img")
    gx0, gy0 = lon2x(lon_w, z) * n - tx0 * n, lat2y(lat_n, z) * n - ty0 * n
    gx1, gy1 = lon2x(lon_e, z) * n - tx0 * n, lat2y(lat_s, z) * n - ty0 * n
    crop = img.crop((int(gx0), int(gy0), int(gx1), int(gy1)))
    tw = 1536
    crop = crop.resize((tw, max(1, round(tw * crop.height / crop.width))), Image.Resampling.LANCZOS)
    crop.save(os.path.join(OUT_DIR, "terrain.jpg"), quality=85)
    print(f"wrote {OUT_DIR}/terrain.jpg ({crop.width}x{crop.height})")


if __name__ == "__main__":
    main()
