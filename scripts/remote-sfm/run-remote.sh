#!/usr/bin/env bash
# Runs ON the GPU box (RunPod pod). Every phase's full output goes to
# logs/ inside the run directory; exit codes are recorded; a failing
# phase never discards what came before it. The local side fetches this
# whole directory back (fetch.sh), so nothing is lost for debugging.
#
# Usage:   run-remote.sh <frames_dir> <out_dir> [-- extra visloc args...]
# Example: run-remote.sh ~/frames ~/run/out -- --refine-intrinsics
#
# Env overrides:
#   VISLOC_DIR   visloc-rs clone location        (default ~/visloc-rs)
#   WIDTH/HEIGHT image dimensions                (default 1920 1080)
#   FX/FY/CX/CY  initial intrinsics              (default: 26 mm-equiv)
#   TOOLCHAIN    force a rust toolchain version  (default: repo's pin)

set -uo pipefail

FRAMES_DIR=${1:?usage: run-remote.sh <frames_dir> <out_dir> [-- visloc args...]}
OUT_DIR=${2:?usage: run-remote.sh <frames_dir> <out_dir> [-- visloc args...]}
shift 2
[ "${1:-}" = "--" ] && shift
EXTRA_ARGS=("$@")

VISLOC_DIR=${VISLOC_DIR:-$HOME/visloc-rs}
WIDTH=${WIDTH:-1920}
HEIGHT=${HEIGHT:-1080}
# 26 mm equivalent on a 36 mm-wide sensor: fx = (W/2)/tan(atan(18/26)).
FX=${FX:-$((WIDTH * 7222 / 10000))}
FY=${FY:-$FX}
CX=${CX:-$((WIDTH / 2))}
CY=${CY:-$((HEIGHT / 2))}

# Non-interactive shells don't source the profile; find cargo explicitly.
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then
  . "$HOME/.cargo/env"
fi

RUN_DIR=$(dirname "$OUT_DIR")
LOGS="$RUN_DIR/logs"
mkdir -p "$LOGS" "$OUT_DIR"

log() { echo "[$(date -u +%Y-%m-%dT%H:%M:%SZ)] $*" | tee -a "$LOGS/run.log"; }

# --- phase 0: environment capture (never fatal) ----------------------------
{
  echo "== date: $(date -u)"
  echo "== uname:"; uname -a
  echo "== cpu: $(nproc) cores"
  lscpu 2>/dev/null | grep -Ei 'model name|avx' | head -6
  echo "== mem:"; free -h 2>/dev/null
  echo "== disk:"; df -h "$RUN_DIR" 2>/dev/null
  echo "== nvidia-smi:"
  nvidia-smi 2>&1 || echo "(nvidia-smi failed)"
  echo "== cargo: $(cargo --version 2>&1 || echo none)"
  echo "== rustc: $(rustc --version 2>&1 || echo none)"
  echo "== visloc rev: $(git -C "$VISLOC_DIR" rev-parse HEAD 2>&1 || echo none)"
  echo "== visloc status:"
  git -C "$VISLOC_DIR" status --short 2>&1 | head -20
  echo "== frames: $(ls "$FRAMES_DIR" 2>/dev/null | wc -l) files, $(du -sh "$FRAMES_DIR" 2>/dev/null | cut -f1)"
} > "$LOGS/env.log" 2>&1
{ vulkaninfo --summary 2>&1 || echo "(vulkaninfo unavailable)"; } > "$LOGS/vulkan.log"
log "env captured (env.log, vulkan.log)"

# --- phase 1: build ---------------------------------------------------------
# Auto-detect: only build the wgpu (gpu) feature when a real GPU Vulkan
# device is present. llvmpipe/lvp is a CPU implementation — useless here.
# Default OFF: a GPU build is only attempted when a real (non-software)
# Vulkan device is proven. Missing vulkaninfo also means OFF.
real_count=$(grep -iE 'deviceName' "$LOGS/vulkan.log" | grep -icvE 'llvmpipe|lavapipe|lvp|softpipe|swiftshader' || true)
if [ "$real_count" -gt 0 ]; then
  GPU=on
else
  GPU=off
  log "no real GPU Vulkan device (none found, or only software rasterizers) → building CPU-only"
fi
log "building visloc-rs (release, gpu feature: $GPU) ..."
if [ "$GPU" = off ]; then
  if (cd "$VISLOC_DIR" && cargo build --release --example unordered_sfm_demo \
        --features image-io) > "$LOGS/build.log" 2>&1; then
    log "build ok (cpu)"
  else
    log "BUILD FAILED rc=$? — see logs/build.log; aborting"
    echo "build=1" > "$LOGS/exit-codes.txt"
    exit 1
  fi
else
  if (cd "$VISLOC_DIR" && cargo build --release --example unordered_sfm_demo \
        --features gpu,image-io) > "$LOGS/build.log" 2>&1; then
    log "build ok (gpu feature)"
  else
    log "BUILD with gpu feature FAILED rc=$? — see logs/build.log"
    log "retrying without gpu feature ..."
    if (cd "$VISLOC_DIR" && cargo build --release --example unordered_sfm_demo \
          --features image-io) > "$LOGS/build-nogpu.log" 2>&1; then
      GPU=off
      log "build ok (cpu fallback)"
    else
      log "BUILD FAILED again rc=$? — see logs/build-nogpu.log; aborting"
      echo "build-build=1 build-nogpu=1" > "$LOGS/exit-codes.txt"
      exit 1
    fi
  fi
fi

# --- phase 2: run -----------------------------------------------------------
BIN="$VISLOC_DIR/target/release/examples/unordered_sfm_demo"
if [ "$GPU" = on ]; then
  GPU_FLAGS=(--gpu-match --gpu-sift --gpu-ba)
else
  GPU_FLAGS=()
fi
CMD=("$BIN"
  --feature-extractor sift
  --images-dir "$FRAMES_DIR"
  --width "$WIDTH" --height "$HEIGHT"
  --fx "$FX" --fy "$FY" --cx "$CX" --cy "$CY"
  --out-colmap "$OUT_DIR"
  "${GPU_FLAGS[@]}"
  "${EXTRA_ARGS[@]}")

printf '%q ' "${CMD[@]}" > "$LOGS/cmd.txt"
log "running: $(cat "$LOGS/cmd.txt")"
"${CMD[@]}" > "$LOGS/run-sfm.log" 2>&1
rc=$?
echo "build=$([ "$GPU" = on ] && echo 0 || echo 2) sfm=$rc" > "$LOGS/exit-codes.txt"
log "sfm finished rc=$rc (full output: logs/run-sfm.log)"

# --- summary ----------------------------------------------------------------
if [ -f "$OUT_DIR/images.txt" ]; then
  n=$(( $(grep -cE '^[0-9]+ ' "$OUT_DIR/images.txt" || echo 0) / 2 ))
  log "registered images: $n"
fi
if [ -f "$OUT_DIR/points3D.txt" ]; then
  log "sparse points: $(grep -cE '^[0-9]+ ' "$OUT_DIR/points3D.txt" || echo 0)"
fi
log "done — fetch $RUN_DIR back to the dev box"
tail -30 "$LOGS/run-sfm.log" 2>/dev/null | sed 's/^/  /' | tee -a "$LOGS/run.log" || true
exit $rc
