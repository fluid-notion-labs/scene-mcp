# GPU runner — RunPod + R2 + cloudrust adaptation

Design for running SfM (and later GPU) jobs on rented GPUs, reusing the
cloudrust machinery. Status: design (v1 runs manually; see
`docs/sfm-experiments-2026-10-10.md` for the first live run).

## Problem

The dev box has no usable GPU (old Radeon, no Vulkan driver — see the
experiments doc). SfM jobs need a GPU for minutes at a time. Requirements:

1. Start a GPU instance on demand, from the controller (a session daemon,
   later a cloudrust-style DO).
2. Ship data (videos / extracted frames) to the instance fast. The
   RunPod SSH proxy is ~150 KB/s — unusable for 100+ MB payloads — while
   instance *download* bandwidth is ~9 Gbps. So the data plane must be a
   storage service the instance pulls from, not a push over SSH.
3. **Guaranteed stop when the job is done** — success or failure. A
   forgotten GPU instance is a leak; cloudrust's idle-alarm discipline
   (activity heartbeats, alarm → snapshot → stop) is the pattern.
4. Everything about the run comes back for debugging: environment capture,
   build logs, exact commands, exit codes, outputs (see
   `scripts/remote-sfm/run-remote.sh`).

## Architecture

```
controller (local daemon, later SessionDO-like)
  │ 1. provision instance        → RunPod API (or Pulumi)
  │ 2. publish payload           → R2 bucket (broadband upload, one-time)
  │ 3. instance pulls payload    → instance's 9 Gbps, R2 egress is free
  │ 4. run job                   → runner script logs everything
  │ 5. collect results           → results pushed to R2, controller pulls
  │ 6. destroy instance          → on completion AND on a deadline watchdog
  ▼
R2 = the data plane (videos, frame sets, results, logs)
```

- **R2 for video hosting.** The same account as cloudrust
  (`cloudrust-chunks` bucket today; a dedicated bucket later). R2 egress
  is free, so instance→R2 pulls cost nothing and run at line speed.
  Read access goes through a tiny gate worker (`r2gate`: GET
  `/<key>?t=<secret>` streams the object) — R2's own public-dev-URL
  toggle is dashboard-only; the gate worker is the scriptable equivalent.
  For privacy-sensitive payloads, the gate secret + short-lived keys are
  the v1 story; revisit if this becomes habitual (see the experiments
  doc's privacy note).
- **cloudrust machinery reuse.** The chunk layer (`vendor/cloudrust`:
  CDC chunking, content-addressed store, verified delta apply) replaces
  "upload a tarball" when payloads get big or repetitive: chunk-level
  dedupe means a new video's frames share chunks with the previous run's,
  and interrupted uploads resume. The R2 bucket is already a
  content-addressed chunk store — the adaptation is pointing the
  chunk-store backend at R2 and the apply step at the instance.
- **Lifecycle guarantee.** Two mechanisms, belt and braces:
  1. The runner script's last step is always "report done"; the
     controller destroys the instance when it sees the report.
  2. A deadline watchdog: if no heartbeat/completion within N minutes,
     destroy the instance and mark the run failed. (cloudrust's idle
     alarm, minus the snapshot — GPU instances have no snapshot worth
     keeping; the artifacts are in R2.)
- **IaC: none — stay with cloudrust as-is** (decided; assessment below).

## IaC: not needed; cloudrust's own code is the controller

Decision: do not adopt an IaC tool. The cloudrust controller (Rust CLI
and/or TS worker) calls the RunPod REST API directly for the one
resource type we have — a pod — and owns the lifecycle itself
(start → await → destroy). This was validated on the first run: the
entire lifecycle is two REST calls plus SSH/R2 transfers.

Assessment that led here (kept for the record):

| | Terraform + community RunPod provider | Terragrunt | Pulumi |
|---|---|---|---|
| Language | HCL | HCL (wrapper) | TS/Go/Python/.NET — **no official Rust SDK** |
| RunPod support | community provider (`jr0dd/terraform-provider-runpod`), pods OK, newer RunPod features lag | n/a (same provider) | no native provider; would bridge the TF provider or wrap the REST API as a dynamic provider |
| Embedded in a controller | awkward (exec + parse plans) | more awkward (extra layer) | clean for TS, not for Rust |
| State | local file at our scale | adds remote-state boilerplate | Pulumi cloud or self-hosted backend |
| One resource type | fine | pure overhead | fine |

- **Terragrunt: eliminated.** It solves multi-environment/state-drudgery
  problems we don't have; it is a layer on Terraform, not an
  alternative.
- **Pulumi** was the leading candidate while the controller was assumed
  to be TypeScript; with the controller in Rust (cloudrust as-is) it
  would add a second-language tax for no gain over direct API calls.
- **Terraform** would be the fallback if the stack ever grows past what
  direct API calls manage comfortably (pods + volumes + buckets + gate
  workers) — revisit then.

## Infra notes (learned setting up the first run)

- RunPod REST: `https://rest.runpod.io/v1/pods`, `Authorization: Bearer`
  header (GraphQL `api.runpod.io` is the legacy surface; `podRent` etc.
  no longer exist there). Create pod with
  `{"cloudType":"COMMUNITY","gpuTypeIds":[...]}`-style body; `gpuTypeIds`
  accepts a preference list and the API picks availability
  (3090 was out of stock; landed an A4000 16 GB at $0.17/hr).
- SSH is always via RunPod's TCP proxy (`<pod-ip>:<mapped-port>`); there
  is no direct routable IP on community pods, hence the R2 data plane.
- Image: `runpod/pytorch`-style CUDA devel images have NVIDIA userspace libs
  but **no Vulkan ICD** and, on the observed A4000 instance, the NVIDIA
  ICD registers but returns NULL for all Vulkan entry points (CUDA fine).
  The runner script detects "only llvmpipe" via `vulkaninfo` and falls
  back to the CPU build automatically; a real wgpu run may need an image
  with a working Vulkan stack — test on a 4090-class instance.
- Key handling: API key in `~/.config/runpod/api_key.env` (0600,
  gitignored source), SSH keypair `~/.ssh/runpod_sfm`.

## Open questions

- Which RunPod instance types expose working Vulkan (needed for the
  wgpu path)? Test on a consumer card (4090/5080) next run.
- Pulumi backend location (Pulumi cloud vs. self-hosted in R2).
- Where the controller lives: local daemon first (like `cloudrust
  serve`), SessionDO later if runs should be triggerable from anywhere.
