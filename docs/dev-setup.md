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
| `installations/scene-mcp` (this repo, geo) | **8790** | geo work (8789 ended up held by a live nursery/scene-mcp scene-api, so geo took the next port) |
| `nursery/scene-mcp` (sibling checkout) | **8787** (a debug scene-api is currently squatting 8789) | everything else; owns the user-level MCP config |
| `nursery/scene-mcp-materials` (sibling checkout) | **8788** | materials/spatial-features work |

scene-api reads its bind address from `SCENE_API_ADDR` (default 8787), so
this repo runs:

```
SCENE_API_ADDR=127.0.0.1:8790 cargo run -p scene-api
# viewer at http://127.0.0.1:8790/viewer/
```

Bind to `0.0.0.0` for external/LAN access (tablet, other machines) — the
viewer is then reachable at `http://nick-MacPro5-1.local:8790/viewer/`:

```
SCENE_API_ADDR=0.0.0.0:8790 cargo run -p scene-api
```

Never push scenes to 8787/8788/8789 from this repo — those are the
siblings' live scenes. From here it's 8790 and never anyone else's. In-memory scenes are lost when a scene-api process dies, and a
wrong push overwrites whatever the other session had in the viewer.

### Port ownership checks (this actually happened)

Ports get hijacked: a restarted session, a `cargo run` from the wrong
directory, or a lazy default (`SCENE_API_ADDR` unset → 8787) can put a
sibling checkout's binary on your port. Symptom: your routes 404 while
`/health` answers fine — the *other* checkout's server is answering.
Happened 2026-10-21: a `nursery/scene-mcp` release binary was listening
on **8790**, so `/viewer3` 404'd with no error anywhere.

Before trusting a port, verify the owner:

```sh
ss -tlnp | grep 8790                       # PID of the listener
ls -l /proc/<PID>/exe /proc/<PID>/cwd      # which checkout's binary, where from
tr '\0' '\n' < /proc/<PID>/environ | grep SCENE_API_ADDR
```

If it's not your checkout's binary: kill the PID, restart with your
binary and explicit `SCENE_API_ADDR` (backgrounded with `setsid`, so it
survives the shell). Don't start a second listener "to be safe" — the
port conflict just moves the confusion somewhere else.

## MCP config

Pi reads user-level servers from `~/.pi/agent/mcp.json` and project-level
overrides from `.pi/mcp.json`; a project entry with the same name replaces
the user-level one. That is how the two checkouts get different MCP
servers without touching the shared file:

- `~/.pi/agent/mcp.json` — `scene-mcp` runs `cargo run -p scene-mcp` with
  `cwd` = the sibling checkout and `SCENE_API_URL=...8787/api/scene`.
  Other pi sessions anywhere get this.
- Each checkout also carries a project override `.pi/mcp.json`
  (same server name, no `cwd` — defaults to the session dir):
  this repo → `SCENE_API_URL=...8790/api/scene`,
  `scene-mcp-materials` → `SCENE_API_URL=...8788/api/scene`,
  `scene-mcp` → `SCENE_API_URL=...8787/api/scene`. A pi session opened in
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
- **Agent shells kill background children.** A process launched with plain
  `nohup ... &` from an agent bash call is killed when that call returns.
  Use `setsid` so it survives:

  ```
  setsid env SCENE_API_ADDR=127.0.0.1:8790 nohup cargo run -q -p scene-api \
      > tmp/scene-api-8790.log 2>&1 < /dev/null &
  ```

- **Scenes are in-memory.** scene-api holds the current scene in RAM
  (seeded with the sample workbench unless `SCENE_API_EMPTY=1`). A push
  replaces it wholesale; a restart loses it. The authoritative copy is the
  GLB at the MCP session's save path — after a server restart, make any
  mutating MCP call and the session's `scene-mcp` re-pushes its whole
  scene, which is also the recovery path for an accidental clobber.
- **`tmp/` is gitignored scratch** — demo scenes, server logs. Real assets
  live in `work/` (also gitignored) and show in the viewer's Projects menu.
