#!/bin/sh
# Fetch real-world terrain into the live scene over HTTP — no stdio bridge.
# The scene-api endpoint does the tile fetch (DEM + imagery), mesh build and
# node creation; this is just a curl with a friendly arg order.
#
# usage: tools/geo/terrain.sh <lat> <lon> [zoom] [samples] [span_m] [provider]
#   span_m absent -> single tile (z 0..15, default 13)
#   span_m set    -> area square of span_m metres (z 0..19, DEM clamped z15)
#   provider      -> DEM provider id (see GET /api/geo/providers)
#
# Needs scene-api running; SCENE_API_ADDR (default 127.0.0.1:8790) or
# SCENE_API_URL (full base, e.g. http://127.0.0.1:8790) pick the server.
set -e

API="${SCENE_API_URL:-http://${SCENE_API_ADDR:-127.0.0.1:8790}}"
[ $# -ge 2 ] || { echo "usage: $0 <lat> <lon> [zoom] [samples] [span_m] [provider]" >&2; exit 2; }
lat=$1; lon=$2; zoom=${3:-}; samples=${4:-}; span=${5:-}; provider=${6:-}

body="{\"lat\":$lat,\"lon\":$lon"
[ -n "$zoom" ] && body="$body,\"zoom\":$zoom"
[ -n "$samples" ] && body="$body,\"samples\":$samples"
[ -n "$span" ] && body="$body,\"span_m\":$span"
[ -n "$provider" ] && body="$body,\"provider\":\"$provider\""
body="$body}"

exec curl -sS -X POST "$API/api/geo/terrain" -H 'content-type: application/json' -d "$body"
