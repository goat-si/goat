# Design owner: lane questions, PRD, Paper

## Answering lane questions (design owner)

1. Decide, citing the PRD page or v1 `file:line`. Prefer v1 behaviour unless a written GOAT 2 decision says otherwise; when a lane shows the PRD contradicts v1, the PRD was wrong unless the difference was deliberate.
2. Send the answer to the asking lane, and send any rule that changes another lane's work to that lane too.
3. Record it: PRD page + `prd-src/decisions.md` (append a dated row, never rewrite old rows) + `docs/DECISIONS.md` / `docs/lanes/PART1.md` on `goat2` when it is a fixed decision.
4. If Jun asked for a design, or a new visual direction must be agreed first, do the Paper step below; otherwise build from Paper's look + GOAT 1 code without a board.

## PRD updates

- The PRD is private. Never re-enable GitHub Pages or make `goat2-design` public, and never copy PRD pages that cite third-party source into the public `goat2` repo; link to `https://goat2.lidgeai.com/prd/...` instead.
- Lanes may propose PRD edits; they ask first, edit only after an OK, and report the commit hash. Verify every hash with `git show --stat` (only the agreed files and lines).
- Commit only the files you touched (`git add <files>`), `npm run build` must pass, `git pull --rebase origin main`, `git push origin HEAD:main`. **Never `npm run ship` or `git add -A`** (several agents edit this repo). Then deploy: `CLOUDFLARE_ACCOUNT_ID=<id from goat2-design scripts/ship.sh> npx -y wrangler pages deploy _site --project-name goat2-design --branch main --commit-dirty=true` (wrangler OAuth must include the LIDGE AI account: `wrangler whoami`). Verify with `curl -I https://goat2.lidgeai.com/prd/` → 302 to `lidgeai.cloudflareaccess.com` (never 200 without a login).
- Korean, plain words, short tables, Mermaid for flows. Mark proposals `제안` until Jun decides. Keep `roadmap.md` checkboxes and the Part pages' status tags current with merge hashes.

## Paper is optional (owner rule 2026-11-30, supersedes "every UI-affecting decision")

Paper is NOT required for a screen to ship, and do NOT try to put every screen into Paper (owner: "절대 그러면 안 된다"). A screen that has a Paper board follows it. A screen without one is built straight away from Paper's design sense (tokens, colours, spacing, window frame) + `docs/DESIGN.md` + GOAT 1's real UI code (file:line in PROVENANCE); never park it as Planned waiting for a board. Draw or update a Paper board only when Jun asks for a design, or when a new visual direction must be agreed before code (e.g. a redesign Jun rejected v1's look for). Lanes never wait on Paper.

## Paper sync (only when a board is wanted)

Use the `paper-design` skill (in-page API only, **never the Paper MCP**).

1. When a board is wanted, change the one SSOT board (or its platform clone boards); never add v1/v2 boards side by side.
2. Code follows the board: re-export with `get_jsx` (`includeNodeIds:false`) and regenerate `apps/web/src/paper/parts.tsx` with `scripts/paper-parts.py`. Interactive parts copy values from the export only.
3. Write the same decision in the PRD (`ux.md` / `decisions.md`) and `docs/DECISIONS.md`, and keep the pinned Paper comment's PRD + prototype links current.
4. Lanes cannot edit Paper: when a lane's change affects what people see (states, rows, copy), the owner updates Paper.
- Where v1 has the surface and Jun accepts its look (thread timeline, composer, queue), the board is drawn from the RENDERED v1 components (`scripts/paper/render-v1-boards.mjs` on goat2). Where Jun rejects v1's look (providers, machines/connections), redesign for GOAT 2 with `cxc-dev-design` (+ a Neon `gemini-4-neon` critique), keep every v1 capability (inventory file next to the boards, each feature mapped to a board), never page-in-card-in-modal nesting.
- **Settings configures, the rail operates** (owner rule 2026-11-29): providers and machine setup live in Settings (settings nav replaces the 256px sidebar; list + detail inside the main pane); the rail Fleet view only shows live state and quick actions and deep-links to Settings. Cloud providers are opt-in per provider; pure cloud platforms only when added.
- Standing visual rules: 40px top bar, 44px rail, workspace flush to the window's bottom/right with both left corners 14px and a 0.5px `#E2E2E2` border on top+left only; one blue dot `#0169CC` for "needs you" (status dots on Providers/Machines may use the data colours drawn there); rail shows the main bot + pinned bots; moving face instead of spinners; bot replies in gray bubbles; English copy first.
