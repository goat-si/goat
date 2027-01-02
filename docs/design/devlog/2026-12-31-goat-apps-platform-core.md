# GOAT Apps platform: Rust core (Track A-Core)

## Goal

A person installs an app from one commit of a public GitHub repository, opens it in GOAT and decides who may
use it. The app keeps its data on this machine. Agents find its tools with `goat_apps.discover` and call them as
`app.<slug>.<tool>`. This entry covers the host. The window (Track A-Web) and GOAT Canvas (Track B) are separate.

## Baseline & Audit Evidence

- Baseline `c848569e7cc` (2026-12-31). GOAT 1 has no apps, no artifact storage and no frame bridge, so there is no v1
  behaviour to compare.
- Observed: `crates/goat2-host-kit/src/http_guard.rs:921` refuses `Origin: null`, and
  `apps/desktop/src/window/subframeNavigationPolicy.ts:165` lets frames load only from two routes. A sandboxed page
  therefore cannot load its own script files from the host.
- Observed: `SharedMcpStdioPool` (`crates/goat2-host-mcp/src/mcp/stdio_pool.rs`) had no production caller. It could not
  send notifications.
- Observed (2026-12-31, codeload.github.com): the zip of a commit carries the full commit SHA as its comment, also when it
  was asked for by a short SHA. An unknown SHA answers 404.
- Plan audit by an independent reviewer: GO-WITH-FIXES, 7 blockers, all taken into the plan before the build.

## Decisions

| Decision | Why |
|---|---|
| Storage revisions are counted by SQLite triggers, without a new schema version | An older build can still open the file, and its writes count too |
| A deleted key leaves its revision in `kv_floor` | A key that is made again never gets an old revision back, so a stale writer cannot win |
| An app page is one document, written by the host from the bundle | The sandbox has no origin. Code-split scripts are refused at install |
| App pages lie inside a sealing page with `frame-src 'none'` | See "Navigation" below |
| App frames use the artifact render route, handles and storage route | One sandbox and one set of checks. App storage is still a separate store |
| Live events are a long poll on `/api/artifacts/storage/events` | Works the same over loopback and Pen. Its open wait also tells the host which frames are open |
| Consent for a level 2 program is for one bundle hash | Another commit, a remix or another command needs a new consent |
| An update keeps grants, except for what it adds | New permissions stay off. A new or changed tool, its description included, closes the app to agents, bots and outside clients |
| `app.<slug>.<tool>` is one catalog entry, `goat_apps.call`, with the name in its arguments | A bot or an outside client cannot learn what is installed: every name looks the same to the router and to `goat_describe`, and the hub gives one refusal for a closed and a missing app |
| A thread counts as whoever started it, however far back | A client from outside could otherwise launch a local agent and use its rights. A start this machine cannot read (another machine, a deleted thread) counts as from outside |
| One lock per app, held while a window or a program is opened, not while it answers | A change of an app ends what was opened before it. A program that hangs delays nobody else |
| HTTP routes in goat2-host-ws, program runner in goat2-host-mcp | goat2-host only wires, and its line ratchet is full |
| App tools are `write` and their output is untrusted | A manifest is not proof that a tool only reads |
| 240 storage writes a minute for apps (artifacts: 30) | A canvas saves while a person draws |
| Contract 2.3 `window.goat.tools` | Level 1 apps have no process, so an open frame answers their tools (coordinator, 2026-12-31) |

### Removing an app (2027-01-02)

The removal is committed first, with a row in `app_removals`. Then GOAT deletes what the app stored, and the row goes. What was
cut off is finished when the store opens, or before the same app is installed again, so no app installed later finds old
data (one exception is gap 12). Before, the data went before the commit, and a host that died in between left the app installed without it.

- "What the app stored" is its key-value storage and its large files in `assets/`. Both go after the commit.
- Storage that cannot be deleted no longer keeps the app. It goes, the answer says in `note` that something is left, and the
  log names the reason. Until it is gone the app cannot be installed again.
- The unpacked program goes too. A folder that is stuck is named in the same way and keeps nobody from installing the app.
  The store clears the folders of all programs when it opens, since each program starts in a fresh one.
- The table has no new schema version, because an older GOAT has to open the file. If an older GOAT installed the app again
  meanwhile, its data stays.

### Navigation

Tested in GOAT's browser with the frame policy as served, a page that allows `https:` frames around it, and
`https://example.com` as the target:

| Attempt | Before | With the sealing page |
|---|---|---|
| form, `base`, image, `fetch`, top navigation | blocked | blocked |
| `location.href`, `<meta http-equiv="refresh">`, link click | **left the frame** | blocked |

A control page without a policy did load the target, so the test can fail.

### Deviations from M0

- `goat_apps.discover` is not in the always-listed tools. The registry test allows only `goat_describe` and `goat_call`
  there, and the prompt budget is a ratchet. Agents find it through `goat_describe`.
- `ui.slots` has no `modal`: nothing shows it yet. Fields a build does not know are ignored and grant nothing.
- `permissions.network` can be declared but is never granted.
- `storage.set` also takes `keepConflict: true`, which stores the losing value as `conflict/<key>/<ms>`.

## Interfaces for the window

- `POST /api/apps/rpc/{op}` with the UI token: `list`, `get`, `preview_github`, `install_github`, `update_sha`, `uninstall`,
  `set_permissions`, `remix_local`, `publish_prepare`, `open`, `close`, `tool_result`. Errors are `{code, message}`.
- `GET /api/apps/files/{appId}/{path}` and `GET /api/apps/export/{appId}`, also with the UI token.
- `POST /api/artifacts/storage/{get|getWithRev|set|delete|keys|events}` with the frame's handle. `value` is what the
  frame's promise resolves to. A conflict is HTTP 409.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/goat-apps-platform-core` | Track A-Core | this entry | see the branch; not merged |

Files outside the lane's list, each approved by the coordinating thread on 2026-12-31: `goat2-host-mcp` (`handlers.rs`,
`outside_client.rs`, `mod.rs`, `stdio_pool/notify.rs`, `goat_app_sidecars.rs`), `goat2-host-mcp-dispatch`
(`host_surface.rs`), `goat2-host-ws` (`goat_apps_http.rs`), and the regions `scripts/mcp-catalog-codegen.ts` writes in the
engine crates with the group line in `goat2-host-core`. The new catalog path also needed one arm in each of three
registry tests of `goat2-host-mcp`.

## Verification Proofs

All on macOS, 2026-12-31. Tests ran on `bbb36c79219`; the commits after it change only
`goat2-host-ws/tests/route_wire_classification.rs` and this entry.

| Check | Result |
|---|---|
| `cargo clippy --locked --all-targets -- -D warnings`, the nine crates with changed production code outside the generated regions | exit 0 |
| `cargo test --locked`, 13 crates (contracts, store, assets, ports, catalog, mcp, dispatch, ws, core, host, three engines) | 10488 passed, 173 failed, 30 ignored |
| the 173 again with `TMPDIR` outside `/private/var`, as CI does (`/tmp/t`) | 135 pass |
| 2 of the remaining 38: the app routes had no wire class | fixed, `route_wire_classification` 5 of 5 |
| 6 of them, run again without other load | pass |
| the other 30 | fail the same way on the baseline `c848569e7cc` |
| failures only on this branch | 0 |
| `.dSYM` bundles in `target/debug/deps` | 0 |
| ratchets, layers, catalog codegen | clean |
| `scripts/check-discipline.ts` | one finding: PR size, +4248 production lines |

The 30 are ten `stdio_pool::teardown_tests` (they wait for the end of a FIFO, while the app runner's own test asks the
kernel for the process and passes), nine engine launch and probe tests, and eleven host tests about bots, fenced threads,
setup scripts and the workflow sandbox.

By hand, in GOAT's browser against a scratch host: an app page with a script, a style and WebAssembly stored data with
revisions, got a conflict and its copy, saw its own changes, attached a chip and answered a tool call from the hub. The
real GitHub download, a wrong commit and an unknown commit were tried once through the production fetcher.

Independent review: plan audit, then three rounds on the code. The last round had no blockers. Its remaining points
were fixed, except those under Open Gaps.

NOT RUN: Linux and Windows, `cargo test --workspace`, the packaged app, the real window of Track A-Web, a phone.
NOT RUN: a level 2 app from GitHub end to end. Its runner was tested with a shell program that keeps the MCP handshake.

### Removing an app (2027-01-02)

On plain goat2 `55f25f6426`, with a removal that cannot be committed, the store's test found the app without its data every
time. On a real host, "a host killed while it uninstalls has the whole app afterwards or nothing of it" failed in 1 of 8 runs
of twelve rounds each. With the change it passed 24 of 24, and the store's test passes. The results on the final head are in
the pull request.

NOT RUN: Linux and Windows, a real power loss, an older GOAT on the same folder.

## Open Gaps

1. The pull request is over the 500-line limit. The coordinator has to split it or declare it.
2. GitHub also serves the commits of forks under the name of the parent repository. The pin proves which commit was
   installed, not that the named owner wrote it. The preview should say so, or the host should ask GitHub for the branch.
3. Plain artifact frames can still navigate away in a browser. App frames cannot. The desktop app blocks both.
4. The HTTP routes exist only on this machine: no phone, no hosted web and no other machine of the mesh yet.
5. A shell from before this change drops `expectedRev` and writes without a check. Core and Web have to ship together.
6. A program (level 2) runs with the person's own rights. Consent names its command, and PATH decides which program that is.
7. The hosted web page for frames has a fixed policy without WebAssembly, so apps with `runtime.wasm` will not run there.
8. A tool call whose event is lost with its connection ends after 15 seconds as `app_tool_timeout`.
9. An app tool named `wait` or ending in `_wait` is refused in Code Mode cells, like every blocking wait.
10. Contracts of `goat_app.rs` are not exported to TypeScript, because `packages/` was outside this lane.
11. The window does not show the `note` of a removal that left something. Only the agent's answer and the log have it.
12. A removal that was cut off, then an older GOAT that installs the same app: it finds the old data.
