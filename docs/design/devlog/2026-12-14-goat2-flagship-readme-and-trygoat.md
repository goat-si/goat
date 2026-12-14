# GOAT 2 Flagship README, Organization Profile, and trygoat.ai Launch

- **Date:** 2026-12-14
- **Branch (`goat-si/goat`):** `docs/goat2-flagship-readme` (base `origin/goat2` at `b81c3f02e46826186fe82ee7ce3bd8e60d9b57ff`)
- **Companion repositories:**
  - `goat-si/goat-si.github.io` `main` at `fc68ce725e44b5858abf3f6ec09fb8a5dd1b9b36` (deployed live to `https://trygoat.ai`, Cloudflare Pages deployment `https://b2748a21.trygoat.pages.dev`, staging alias `https://goat2-preview.trygoat.pages.dev`)
  - `goat-si/.github` `main` at `17c0e3df50e396f6e960594972404a314fd8c119`

## Scope and Decisions

1. **Repository README & Bespoke SVGs (`goat-si/goat`, `goat-si/.github`)**
   - Positioned GOAT 2 as the primary product across `README.md` and `goat-si/.github/profile/README.md`, leading with the live Nightly channel and the Stable 1.0 release waitlist at `https://trygoat.ai`.
   - Moved GOAT 1 Stable references to a dedicated compatibility section without disparaging GOAT 1.
   - Added dark/light recessed-precision banners and architecture map (`assets/readme/hero-dark.svg`, `assets/readme/hero-light.svg`, `assets/readme/map-dark.svg`, `assets/readme/map-light.svg`), keeping `goat-si/.github/profile/hero-{dark,light}.svg` byte-identical.
   - Aligned technical statements with the `goat2` source tree: 64 workspace crates under `crates/` plus `apps/mobile/modules/goat-pen-rs`; dedicated native drivers (`goat2-engine-codex`, `goat2-engine-claude`, `goat2-engine-cursor`, `goat2-engine-opencode`, `goat2-engine-acp`, `goat2-engine-sdk`); Slack, Discord, and Telegram bot channels; Pen 2 Ed25519 identity + Noise IK over X25519 with negotiated X25519 + ML-KEM-768 hybrid PQ (`PQPrefer` default, `PQRequire` opt-in); desktop/host Ed25519-signed `SHA256SUMS.sig` (with dual Ed25519 + ML-DSA-65 verifier wired for Stable policy in `crates/goat2-host-service/src/update/pq.rs`, embedded ML-DSA key `None` until Stable) and per-ABI `.apk.sha256` on Android beta; UniFFI + Pen 2 on mobile (QUIC protocol-level, not yet offered by mobile negotiation).
   - Preserved SignPath code-signing policy, MIT/T3 Code lineage, `@minpeter` credit, Linux `< glibc 2.38` build notes, and channel isolation table.

2. **Flagship `trygoat.ai` Redesign, SEO/GEO, Real Captures, and Motion (`goat-si/goat-si.github.io`)**
   - Rebuilt `/` and `/ko/` as a 5-act release-waitlist + Nightly early-access site with self-hosted `Geist Variable` + `Geist Mono` (`Pretendard` fallback for Korean), physical studio WebP assets (alpine sky/dusk/dawn, ceramic reliefs, CNC brushed titanium security sculptures), and WebGL2 brushed-metal Pen 2 interactive topology.
   - Replaced hand-coded workspace mockups with real 2x Retina captures (`960w`, `1600w`, `2240w` + mobile `780w`) of the current GOAT 2 web UI (`apps/web` at `bb53137d1d4`) running against the isolated demo host with scrubbed sample host/project names (`studio`, `office-mac`, `build-box`, `dev-linux`, `win-desktop`, `trailhead`, `harbor-api`).
   - Eliminated GPU compositor scroll/hover flicker by reducing `backdrop-filter` from 8 stacked layers to 2 non-overlapping surfaces (fixed header pill + dawn closer card), removing all `transition-duration: 0ms` hover overrides, guarding WebGL2 `ResizeObserver` redraws synchronously on integer dimension changes, and preventing CTA label width shifts on OS detection.
   - Added GPU-composited motion choreography (`transform`/`opacity` only, `prefers-reduced-motion` safe, no-JS fail-open): drifting hero sky, scroll-linked workspace perspective settle, sliding tab pill with zero-CLS real-screen crossfade, one-shot `IntersectionObserver` + scroll-sweep reveals (hash-jump safe), subtle image micro-parallax, desktop LERP hardware tilt/sheen, 3s ambient Pen 2 packet pulses, and sticky dawn curtain reveal.
   - Added complete bilingual SEO/GEO infrastructure: `public/llms.txt`, `public/llms-full.txt`, `src/pages/robots.txt.ts`, `src/pages/sitemap.xml.ts` (69 URLs, 22 localized reciprocal `en`/`ko`/`x-default` + 47 guides), JSON-LD `@graph` with 1:1 visible FAQ (16/16) and HowTo (8/8) parity, 1200x630 sRGB OG PNG cards, and hardened `functions/api/waitlist.js` to store minimal `{ email, ts, source, ref }` metadata matching EN/KO privacy disclosure.
   - Preserved PR #1 Android ABI selection (`src/scripts/android.ts`), `public/goat2-download/index.html` (restored `public/goat2/assets/site.css` and updated `#numbers` anchor), `Settings > Machines > Devices that can connect > Pair a device` pairing path, and `tests/download-pages.test.mjs`.

## Verification Ledger

- **README & SVGs (`goat-si/goat`, `goat-si/.github`):**
  - XML parse validation: 6/6 SVGs PASS; `hero-dark.svg` and `hero-light.svg` byte-identical across both repos.
  - 1280px Chromium raster inspection of all 4 README SVGs: PASS (no overlap or clipping).
  - Relative link & anchor check (88 links, 3 anchors): PASS.
  - `git diff --check`: PASS.
  - `python3 scripts/check-layers.py --manifests`: PASS.
- **Website (`goat-si/goat-si.github.io` at `fc68ce725e44b5858abf3f6ec09fb8a5dd1b9b36`):**
  - `npx astro check`: PASS (0 errors, 0 warnings, 1 pre-existing `scrolling` hint in `AppFrame.astro`).
  - `MARKETING_SITE_URL=https://trygoat.ai npm run build`: PASS (70 pages built).
  - `npm test`: PASS (7/7 tests in `tests/download-pages.test.mjs`).
  - `ui-lint.mjs` static + `--render` against live deployment (`/`, `/ko/`, `/download/`, `/ko/download/`): EXIT 0 (0 FAIL, 0 WARN).
  - `copy-lint.mjs` on EN built `/` and `/download/`: EXIT 0.
  - Playwright 24-pass matrix (EN/KO x Light/Dark x 320/390/768/1024/1440/1920): 0 console errors, 0 horizontal overflow, 0 text < 12px, 0 broken images, 2240w decoded on 2x desktop, no-JS and `prefers-reduced-motion` verified.
  - Live real-Chrome (`aside repl`) check on deployed preview (`/`, `/#faq`, `/ko/`, `/download/`): `blurCount <= 2`, `aboveOrInViewHidden: 0`, `totalUnrevealed: 0` after fast scroll, live tab switching + Pen 2 stage verified.
  - Live production `https://trygoat.ai` HTTP checks: `200` on `/`, `/ko/`, `/download/`, `/ko/download/`, `/download/nightly/`, `/ko/download/nightly/`, `/llms.txt`, `/llms-full.txt`, `/robots.txt`, `/sitemap.xml`, `/goat2-download/`, `/goat2/assets/site.css`, `/og/goat2-home-en-v1.png`, `/og/goat2-home-ko-v1.png`, `/art/app/app-thread-dark-2240.webp`; `301` on `/ko/goat2` and `/ko/goat2/`; `/api/waitlist` invalid email -> `400`, honeypot -> `200`.

## Known Operational Note & Unrun Checks

- **Cloudflare Zone Route for `/goat2`:** `https://b2748a21.trygoat.pages.dev/goat2/` returns `301 -> /` via `_redirects`, while `https://trygoat.ai/goat2/` currently still serves `200` from a legacy Cloudflare zone route/cache pointing to the old early-access `/goat2` page. Removing that legacy Cloudflare zone route on `trygoat.ai/goat2*` will activate the `301 -> /` redirect.
- `NOT RUN:` physical macOS Safari, physical iPhone Safari, and physical Android device testing (verified in Chromium/Chrome and Playwright only).
- `NOT RUN:` live KV write test on `POST /api/waitlist` with a real email (tested invalid email `400` and honeypot `200` to avoid polluting production waitlist KV).
- `NOT RUN:` Lighthouse numeric LCP/FPS trace capture.
- `NOT RUN:` full Rust/Web/Mobile CI suites on `goat-si/goat` (this PR touches only `README.md`, `assets/readme/*.svg`, and this devlog).
