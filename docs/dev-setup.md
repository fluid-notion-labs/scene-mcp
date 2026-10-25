# Two checkouts, two servers — dev setup

We work on two checkouts of this codebase at once, each on its own feature
(e.g. materials/spatial features here, other work in the sibling). Both
build the same crates, so if they share a port or an MCP config they
clobber each other — a scene pushed by one checkout lands in the other's
viewer, and stale binaries answer tool calls. This is the split that keeps
them apart.

## Ports: derived, not fixed

Fixed per-repo ports (8787/8788/8790) are gone. They caused the one
conflict class this repo ever had: a sibling checkout's binary squatting on
"our" port (2026-10-21: a `nursery/scene-mcp` release binary answered
`/health` on 8790 while `/bevy-viewer` 404'd with no error anywhere).

Instead every checkout derives its own port from a hash of its repo path,
inside one shared band, so two checkouts can never collide:

```
project-ports get --json     # -> {"id": "scene-mcp", "base": 8800, "size": 10, "port": 8815}
```

- `project-ports` (installed at `~/.cargo/bin/project-ports`, source in
  `nursery/project-ports`) maps repo path -> port deterministically.
- **scene-api** derives its port the same way at startup and writes the
  actual port to `.scene-api-port` in the repo root. No `SCENE_API_ADDR`,
  no port arguments.
- **Discovery:** anything that needs the server (scene-mcp, curl, the
  viewer) reads `.scene-api-port`. `SCENE_API_URL` is no longer used.
- If `.scene-api-port` is missing or `/health` fails, start the server —
  it self-registers its port. From an **agent shell**, use a transient
  systemd user unit — agent commands run in their own cgroup scope that
  systemd tears down (KillMode=control-group) when the command returns,
  and `setsid`/`nohup` cannot escape a cgroup (this killed several
  servers before the cause was found):

  ```
  systemd-run --user --unit=scene-api-geo --working-directory="$PWD" \
      "$PWD/target/release/scene-api"
  ```

  Stop with `systemctl --user stop scene-api-geo`. From a plain
  interactive shell, `nohup ... &` is fine.

To find the URL programmatically: `port=$(cat .scene-api-port)` →
`http://127.0.0.1:$port/viewer/`. Bind to `0.0.0.0` via
`SCENE_BIND=0.0.0.0` for LAN access (tablet/other machines) — the port
itself still comes from the derivation.

## MCP config

Pi reads user-level servers from `~/.pi/agent/mcp.json` and project-level
overrides from `.pi/mcp.json`; a project entry with the same name replaces
the user-level one. That is how the two checkouts get different MCP
servers without touching the shared file:

- `~/.pi/agent/mcp.json` — `scene-mcp` runs `cargo run -p scene-mcp` with
  `cwd` = the sibling checkout and discovery via `.scene-api-port`.
  Other pi sessions anywhere get this.
- Each checkout also carries a project override `.pi/mcp.json`
  (same server name, no `cwd` — defaults to the session dir):
  this repo → discovery via `.scene-api-port`,
  `scene-mcp-materials` → discovery via `.scene-api-port`,
  `scene-mcp` → discovery via `.scene-api-port`. A pi session opened in
  any of these repos runs *that* checkout's `scene-mcp` and pushes to *its*
  scene-api, regardless of the user-level file. This checkout's override
  is **local-only** (gitignored) and runs the **release binary**
  `target/release/scene-mcp` directly — scans execute in the MCP process,
  and debug builds are ~10x slower. Run `cargo build --release -p
  scene-mcp` after changing scan code or the tools go stale.

`cargo run` in the project config means each session start rebuilds if
needed — MCP tool changes are picked up automatically, no manual step.

## Runtime notes

- **scene-api is not auto-started.** Pi spawns only `scene-mcp`; scene-api
  is started by hand in each repo (see above). Nothing in the code launches
  it, and no pi session will start it for you.
- **Agent shells kill background children — even `setsid` ones.** Each
  agent command runs in its own transient systemd scope; when the command
  returns, systemd kills the whole cgroup. `setsid` escapes the process
  group but not the cgroup. Launch long-lived processes as user units
  instead:

  ```
  systemd-run --user --unit=scene-api-geo --working-directory="$PWD" \
      "$PWD/target/release/scene-api"
  ```

- **Scenes are in-memory.** scene-api holds the current scene in RAM
  (seeded with the sample workbench unless `SCENE_API_EMPTY=1`). A push
  replaces it wholesale; a restart loses it. The authoritative copy is the
  GLB at the MCP session's save path — after a server restart, make any
  mutating MCP call and the session's `scene-mcp` re-pushes its whole
  scene, which is also the recovery path for an accidental clobber.
- **`tmp/` is gitignored scratch** — demo scenes, server logs. Real assets
  live in `work/` (also gitignored) and show in the viewer's Projects menu.
