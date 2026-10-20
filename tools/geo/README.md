# tools/geo — geo data provider fetch tooling

Per-provider scripts for pulling real-world geo data (DEM, imagery, vector) into
scene-mcp experiments and scenes. Full analysis lives in the workflow doc chain
**cx doc.geodata.providers** (overview / quality / pricing / runbooks / tooling)
in the scene-mcp context scope; this README mirrors the plan.

## Current implementation state

- `crates/scene-geo` (Rust, shipped, feature #47): terrarium DEM (AWS Terrain
  Tiles, z0–15) + Esri World Imagery (z0–19), no keys.
- **Terrain import is HTTP-first (features.md #62):** scene-api gains
  `POST /api/geo/terrain` (+ `/api/geo/providers`, `/api/geo/attribution`),
  following the `/api/fence` pattern — the server fetches via scene-geo and
  creates the node in-place. No more Python→stdio→HTTP detour
  (`tools/mcp-terrain.py` becomes a bare curl). Provider registry in
  scene-geo (`provider` arg) replaces hardcoded URLs.
- Nothing else below is built yet — this directory is the plan (features.md
  #61): the scripts' job narrows to batch/offline fetches, keyed providers,
  and vector GeoJSON (Overpass/Overture) — pushing results over HTTP, never
  bridging stdio.

## Layout convention

```
tools/geo/
  _lib/                shared: tile math, metadata writer, attribution
                       constants, url cache (tmp/geo/cache/<sha256-url>)
  <provider>/
    README.md          endpoint(s), auth, limits, license, attribution string
    pyproject.toml     uv-managed deps
    fetch.py           CLI: --lat/--lon/--span | --bbox [--zoom] --out tmp/geo/<provider>/<aoi>
    .env.example       key vars if any (.env itself gitignored)
```

## Contract (every fetch.py)

1. AOI via `--lat --lon --span` or `--bbox w,s,e,n`; optional `--zoom`/`--grid N`.
2. Downloads cached in `tmp/geo/cache/` — repeat runs are free.
3. Writes outputs + `metadata.json`: provider, attribution, AOI, zoom/grid,
   source URLs, outputs, fetched_at, decode notes.
4. Attribution string always present and ready to travel into any scene.
5. Pure CLI; no network at import; ≤64 tiles per patch (same guard as scene-geo).

## Providers

| Phase | Provider | What | Key |
|---|---|---|---|
| 1 | `terrarium` | AWS Terrain Tiles DEM, z0–15 | none |
| 1 | `esri-imagery` | Esri World Imagery tiles, z0–19 | none |
| 1 | `copernicus-dem` | Copernicus GLO-30 DSM (AWS Open Data GeoTIFF) | none |
| 1 | `overpass` | OSM buildings/roads (GeoJSON) | none |
| 1 | `overture` | Overture building footprints (GeoJSON) | none |
| 2 | `opentopography` | aggregator: COP30/SRTM/3DEP crops | free key |
| 2 | `mapbox` | Terrain-DEM v2 + Satellite tiles | token |
| 4 | (scene-geo registry) | Rust provider table replacing hardcoded URLs; `provider` arg on `get_terrain`/`get_terrain_area` | env keys |

Deferred: Google 2D/Photorealistic 3D tiles (ToS/billing), Planet.

## Rules

- All data to `tmp/geo/` (gitignored) — never commit data.
- Keys from env or provider-dir `.env`, never committed.
- Push to scene-api on **8790** in this checkout only.
- Runbook-style step-by-step for each provider: see the `runbooks` section of
  the cx doc chain.
