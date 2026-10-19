# Two checkouts, two servers — dev setup

We work on two checkouts of this codebase at once, each on its own feature
(e.g. materials/spatial features here, other work in the sibling). Both
build the same crates, so if they share a port or an MCP config they
clobber each other — a scene pushed by one checkout lands in the other's
viewer, and stale binaries answer tool calls. This is the split that keeps
them apart.

## Port allocation

| repo | scene-api (HTTP + viewer) | used by |
|---|---|---|
| `nursery/scene-mcp-materials` (this repo) | **8788** | materials/spatial-features work |
| `nursery/scene-mcp` (sibling checkout) | **8787** | everything else; owns the user-level MCP config |
| `nursery/scene-mcp-geo` (sibling checkout) | **8789** | geo/satellite-terrain work (8787 is occupied by scene-mcp's live release server) |

scene-api reads its bind address from `SCENE_API_ADDR` (default 8787), so
this repo runs:

```
SCENE_API_ADDR=127.0.0.1:8788 cargo run -p scene-api
# viewer at http://127.0.0.1:8788/viewer/
```

Bind to `0.0.0.0` for external/LAN access (tablet, other machines) — the
viewer is then reachable at `http://nick-MacPro5-1.local:8788/viewer/`:

```
SCENE_API_ADDR=0.0.0.0:8788 cargo run -p scene-api
```

Current running instance binds `0.0.0.0:8788` (restarted via `setsid`, log
at `/tmp/scene-api.log`).

Never push scenes to 8787 from this repo — that's the sibling's live
scene. The geo checkout has its own port (8789) and its own project
MCP override; from here it's 8788 and never anyone else's. In-memory scenes are lost when a scene-api process dies, and a
wrong push overwrites whatever the other session had in the viewer.

## MCP config

Pi reads user-level servers from `~/.pi/agent/mcp.json` and project-level
overrides from `.pi/mcp.json`; a project entry with the same name replaces
the user-level one. That is how the two checkouts get different MCP
servers without touching the shared file:

- `~/.pi/agent/mcp.json` — `scene-mcp` runs `cargo run -p scene-mcp` with
  `cwd` = the sibling checkout and `SCENE_API_URL=...8787/api/scene`.
  Other pi sessions anywhere get this.
- Both checkouts also carry a project override `.pi/mcp.json`
  (same server name, no `cwd` — defaults to the session dir):
  `scene-mcp-materials` → `SCENE_API_URL=...8788/api/scene`,
  `scene-mcp` → `SCENE_API_URL=...8787/api/scene`. A pi session opened in
  either repo runs *that* checkout's `scene-mcp` and pushes to *its*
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
- **Agent shells kill background children.** A process launched with plain
  `nohup ... &` from an agent bash call is killed when that call returns.
  Use `setsid` so it survives:

  ```
  setsid env SCENE_API_ADDR=127.0.0.1:8788 nohup cargo run -q -p scene-api \
      > tmp/scene-api-8788.log 2>&1 < /dev/null &
  ```

- **Scenes are in-memory.** scene-api holds the current scene in RAM
  (seeded with the sample workbench unless `SCENE_API_EMPTY=1`). A push
  replaces it wholesale; a restart loses it. The authoritative copy is the
  GLB at the MCP session's save path — after a server restart, make any
  mutating MCP call and the session's `scene-mcp` re-pushes its whole
  scene, which is also the recovery path for an accidental clobber.
- **`tmp/` is gitignored scratch** — demo scenes, server logs. Real assets
  live in `work/` (also gitignored) and show in the viewer's Projects menu.
