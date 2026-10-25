# scene-mcp — agent working notes

Lightweight Blender-like 3D scene server over MCP: AI authors models via
typed tools; models stored as glTF/GLB. Milestone plan and rationale in the
research doc `research/scene-mcp/README.md` (parent explorations repo).
What is actually built: `docs/architecture.md`. Known issues:
`research/2026-10-09-review.md`.

Dev (port split + MCP config in `docs/dev-setup.md`):

Scratch work (generated test data, experiments, downloads) goes in
`./tmp/` at the repo root — gitignored, never committed.



Two checkouts of this codebase exist, working different features; servers
don't clash (full story: `docs/dev-setup.md`). Ports come from
**`project-ports`** (in `~/.cargo/bin`): run it in a checkout and it
prints that checkout's unique port from
`~/.local/state/project-ports/registry.toml` (repo range 8810–8819;
`project-ports --json` gives `{"port": N}`). Don't hardcode ports in
scripts — read them from `project-ports`:

- **This repo (`scene-mcp-geo`)** — project-ports assigns **8818**.
  `SCENE_API_ADDR=127.0.0.1:8818 cargo run -p scene-api`; viewer at
  http://127.0.0.1:8818/viewer2/. MCP sessions here use `.pi/mcp.json`,
  which overrides the user-level server with this checkout's release
  `scene-mcp` and `SCENE_API_URL=http://127.0.0.1:8818/api/scene`.
- Other checkouts (materials, installations, sibling nursery) get their
  own port from `project-ports` in their own directory — never push
  scenes to another checkout's port.

`scene-api` serves the static files itself: with it running, `/fixtures/`
and `/work/` are reachable — no extra static server needed. Only if
scene-api is not running, serve the repo root with `serve-directory`
(Rust, already in `~/.cargo/bin`) — not `python3 -m http.server`.
Background processes started from an agent shell must run as transient
systemd user units (`systemd-run --user --unit=<name> ...`) — agent
commands run in a cgroup scope that systemd kills when the command
returns, and even `setsid` cannot escape a cgroup.

```
cargo test --workspace
cargo run -p scene-mcp        # stdio MCP server (pushes to SCENE_API_URL, default 8818 here)
SCENE_API_ADDR=127.0.0.1:8818 cargo run -p scene-api  # HTTP API + viewer2/ (port from project-ports)
serve-directory -l -p 8000 .  # fallback static server (scene-api down)
```

The server is installed in pi as a user-level MCP server (see README
"MCP setup"): tools appear as `mcp__scene-mcp__<tool>` in new sessions —
use those for scene authoring instead of hand-rolled JSON-RPC scripts.

## Commands

- `agents:` — add the instruction that follows to this AGENTS.md, then
  commit the change.
  E.g. `agents: always commit after finishing a logical unit of work`.
- `ac:` — "add command": register a new command in this section, then
  commit the change. Form: `ac: <word>: <what it does>`; afterwards the
  command is invoked as `<word>:` in messages.
  E.g. `ac: log: append a dated line to docs/log.md`.
- `vendor:` — clone the given repos (one or more URLs or local paths,
  space-separated) into `./vendor/`, then commit the change. Use for
  third-party sources kept as research references.
  E.g. `vendor: https://github.com/KhronosGroup/glTF ../other/repo`.
- `fv:` — fork the given repo(s) with `gh` and clone the fork into
  `./vendor/`, then commit the change. If `gh` is not installed, ask the
  user before installing it.
  E.g. `fv: https://github.com/Dicklesworthstone/beads_rust.git`.
- `sv:` — shallow clone (`git clone --depth 1`) the given repo(s) into
  `./vendor/`, then commit the change.
  E.g. `sv: https://github.com/gastownhall/beads.git`.
- `s:` — status: check the status of this repository (git state, cursors
  in `features.md`, recent commits) and get up to speed on where things
  stand. Read-only; no commit. When the scene-mcp MCP tools are
  available in the session, also call `get_viewer_logs` to check what
  the browser viewer has been reporting and `get_viewer_photos` to see
  if the user uploaded reference photos (then `get_viewer_photo` to
  view one).
- Always commit after finishing a logical unit of work (coding,
  documentation, etc).

## Doc workflow

Two living documents with distinct jobs — keep them in sync with code:

- **`features.md`** is the feature queue. It is *append-only, check-off,
  move the cursor*:
  1. New ideas get appended to the bottom of the Queue, one entry per
     feature: checkbox, sequence number, one-line description, acceptance
     criteria, milestone tag if it belongs to one.
  2. Slots are ordered by implementation order — slot an entry into place
     only *before* work starts. Once the cursor passes an item, don't
     reorder above it.
  3. Work strictly top-down from the cursor (`◀ HERE`).
  4. On completion: check the box, move the cursor down, keep the entry
     (it becomes the record that the feature shipped).
- **`docs/architecture.md`** is the living description of what is built.
  Update it *when implementing a feature that changes* the data model,
  id scheme, extras mapping, tool surface, or crate layering — not after
  the fact. It reflects reality, never the plan.
- **README.md** Status/Milestone lines track the coarse milestone position
  only (M0–M5); detail lives in the two docs above.
- **Research doc** (`research/scene-mcp/README.md`, parent repo): update
  only for decisions, not implementation progress.
