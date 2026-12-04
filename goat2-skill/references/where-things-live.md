# Where things live and fixed stack decisions

## Where things live

| Thing | Location |
|---|---|
| Code | `goat-si/goat`, branch `goat2` (**public**, no common ancestor with `dev`). Local `~/Developer/goat2` (worktree of `~/Developer/goat`). Nothing about third-party/proprietary source (e.g. Aside/openaside internals, other vendors' code) goes into this repo: it may only live in the private PRD |
| Feature work | branch `goat2_<feature>` + worktree `~/Developer/goat2_<feature>`, lowercase snake_case (`goat2/<x>` is impossible while `goat2` exists) |
| Rust crates | repo root `Cargo.toml` workspace, `crates/goat2-*` (contracts, thread-store, engine-api, engine-codex, engine-claude, engine-acp, acp-mcp-bridge, engine-sdk, parity, host); Node helper `apps/engine-helper` |
| Code-structure SSOT (owner maintains) | `structure/` on `goat2`: map, processes, data, wire, deps, lanes (incl. which machine and the CURRENT thread id of every lane), gaps. Update it after every merge that changes a boundary; lanes propose, owner edits |
| Lane brief (agents read this) | `docs/lanes/PART1.md` (rules, merge script) + `docs/lanes/PART2.md` on `goat2` |
| Durable decisions (English) | `docs/DECISIONS.md` on `goat2` |
| PRD site (Korean, SSOT for design) | **Private** (owner rule 2026-11-29). Repo `goat-si/goat2-design` is private, GitHub Pages is off and must stay off. Served only at `https://goat2.lidgeai.com/` (`/prd/`, `/app/`, `/motion/`): Cloudflare Pages project `goat2-design` (account id in goat2-design `scripts/ship.sh`), behind Access app `goat2-design` (policy `jun only`; also covers `goat2-design.pages.dev` and `*.goat2-design.pages.dev`). Local `~/Developer/goat2-design`, source `prd-src/` (`part1/`, `part2/`, `decisions.md`, `roadmap.md`). Preview `npm run dev` → `http://127.0.0.1:5174/prd/` |
| Screen looks (SSOT) | Paper file `01M8GDWPDQSBBWW8RMTG12PGCC` ("GOAT 봇 워크스페이스 · 봇 홈 — SSOT"). **Part 4 (device mesh, remote, Home, Machines M1–M7, join J1–J6) lives in its own file `01M8J7ND26Y5SZHT62RK4X71JG` ("GOAT 2 · Part 4 기기 그물·원격")** because the single file got too heavy (owner 2026-11-29); new Parts may get their own file too |
| Paper exports for code | `design/paper/part1/`, `design/paper/part2/` (+ `connections/`) on `goat2` (JSX + JPG + manifest + README), re-exported by the owner via the in-page API |
| GOAT 2 (Dev) app | `/Applications/GOAT 2 (Dev).app`, bundle `si.goat.goat2.dev`, data `~/.goat2-dev`. Lane G builds it on `mac-studio` in a detached `~/Developer/goat2_devbuild` worktree pinned to the origin/goat2 SHA, rsyncs it back, clears quarantine, verifies the signature and the full-SHA stamp. Never build in `~/Developer/goat2` (the merge checkout) |
| Behaviour reference | GOAT v1 `~/Developer/goat` `origin/dev`. Lift once, never chase v1 or upstream T3 |

## Fixed stack decisions

- Host is Rust from the start; UI stays TypeScript/React in Electron. Host binary `goat2-host`, started by Electron main.
- Codex: pinned `codex app-server generate-json-schema` + small serde types, no official protocol crate, no `[patch]` in root. Claude: drive the `claude` CLI stream-json control protocol directly. ACP: Zed `agent-client-protocol` crate. MCP: `rmcp` with GOAT v1's agent-surface shape (`goat_describe` / `goat_call`, 3 result shapes).
- GOAT v1 behaviour is ported with equal behaviour (v1 capability flags + recorded-session scenarios). Deliberate differences are written down as such in `docs/parity/`.
- Quitting the app ends the work. Cloud execution is a separate later design.
