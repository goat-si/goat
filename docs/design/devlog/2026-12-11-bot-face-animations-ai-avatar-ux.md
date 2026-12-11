# Bot Face Animations, Custom & AI Avatar Picker, and Quiet Right-Sidebar Worker UX

## Goal

1. **Richer built-in bot face personality and animations (Web, Desktop, Mobile)**: expand the preset silhouette set (`cat`, `star`, `clover`, `ghost` added to the existing 12 shapes for 16 shapes plus the main bot's classic GOAT head), add subtle expression accents, and upgrade the shared multi-state motion choreographies (`idle`, `reading`, `working`, `waiting`, `finished`, `sleeping`) with natural single/double blinks, glances, breathing float, head tilt, micro-nod, and completion bounce using strictly GPU-compositor transforms (`translate3d`/`rotate`/`scale`) with `prefers-reduced-motion` and offscreen/background pausing.
2. **Unified custom bot face & avatar picker (Web, Desktop, Mobile)**: allow customizing both Main Bot and Member Bots from Bot Inspector (clickable hero face popover), Bot Settings, New Bot dialog, and Mobile Bot Profile Sheet via three tabs: animated presets (with live state preview), **Generate with AI** (reusing `/api/media-gen/capabilities` and `/api/media-gen/generate-image` so both BYOS local CLI and BYOK image models work out of the box, with a non-dead-end setup hint when none is configured), and local image **Upload** (host-stored durable `/api/bots/avatars/av_<hex>.<ext>` with magic-byte verification, `nosniff` + sandbox CSP, `circle`/`rounded`/`square` crop framing, and 1-click reset back to an animated face).
3. **Quiet bot chat with clear right-sidebar worker visibility**: suppress redundant inline worker banners and active-work pills in the bot chat when the right sidebar (`BotInspector`) is already open; tie calm chat live status to the bot's animated face; show a live count badge on the `Activity` tab in `BotInspector` so active/attention-needing background workers remain 1-click inspectable without cluttering chat bubbles. (`crates/goat2-host-ports/src/bot/prompts.rs` intentionally untouched to avoid conflicts with sibling prompt work.)

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `6155a107be4` (2026-12-11).
- Observed in code:
  - `packages/bot-face/src/shapes.ts` previously held 12 shapes and no avatar path/crop validators.
  - `packages/goat2-client/src/shared/botFaceMotion.ts` previously held narrow horizontal eye-only frames with no body motion layer or per-bot variant/phase stagger.
  - `crates/goat2-host-core/src/bot/commands.rs` previously rejected face edits on the main bot (`main` role).
  - `apps/web/src/bot-home/NewBot.tsx` previously kept `[data-goat2-hidden-control="bot-photo"]` hidden.
  - `apps/web/src/bot-home/BotLiveStatusFooter.tsx` and `apps/web/src/composer/ThreadComposerBannerStack.tsx` rendered inline worker indicators even when the right sidebar was already open.

## Decisions

- **Layer 3 avatar HTTP & Pen 2 remote peer proxy (`crates/goat2-host-ws/src/{bot_avatar_http.rs,peer_http_proxy.rs,media_gen_http.rs,ws/peer/mod.rs}`)**: mounted on loopback UI (`lib.rs`), Pen 2 paired phone (`ws/phone.rs`), and capability-gated Pen 2 peer routers (`ReadCards` for avatar GET, `ManageSettings` for upload/adopt/media-gen); `POST /api/bots/avatars` and `POST /api/bots/avatars/from-media` require auth, verify raster magic bytes (PNG/JPEG/WebP/GIF, max 5 MiB), reject symlinks in `<dataDir>/bots/avatars/`, and serve `GET /api/bots/avatars/{filename}` read-only with `X-Content-Type-Options: nosniff` and `Content-Security-Policy: default-src 'none'; sandbox`. Requests carrying `?machine=<nodeId>` proxy 1-hop over `PeerDialer::open_rpc_stream` with bound-device verification, bounded HTTP/1.1 framing, and sniffed raster MIME validation so remote machines execute uploads and AI generation locally without credentials crossing Pen 2.
- **Hosted web Pen blob tunneling & reconnect recovery (`apps/web/src/{hosted/hostedHttp.ts,hosted/hostedPenTransport.ts,bot-home/botAvatarApi.ts,media-gen/useMediaFileSrc.ts}`)**: `resolveBotAvatarUrl` fails closed (`null`) on hosted web instead of exposing virtual `http://goat2.pen` URLs to `<img>`; `useBotAvatarSrc` and `useMediaFileSrc` tunnel validated `/api/bots/avatars/*` and `/api/media-gen/file/*` paths into same-origin `blob:` URLs via `fetchHostedAssetBlobUrl`, clearing on `onClearHostedAssetBlobs` and reloading on `onHostedHttpReady` when the Pen session reopens.
- **Zero `goat2-host-core` ratchet growth**: removing the main-bot face immutability guard yields `-11` production lines (`119669 / 119680`), `+0` fields, `+0` locks, `+0` internal crate dependencies.
- **React Compiler cleanliness**: `apps/web/src/bot-home/BotFacePicker.tsx` and `apps/web/src/bot-home/NewBot.tsx` compile cleanly with `react-compiler-bailouts: 0 / 0`.
- **Color swatch selection styling**: `.bh-face-color-swatch` and `.bh-face-shape-btn` use `[aria-pressed="true"]` instead of `data-selected="true"` so the global list-row `[data-selected="true"]` background rule in `apps/web/src/app.css` does not override active swatch fills.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat2_feat-bot-face-animations-ai-avatar-ux` | Lead (`gemini-4-neon`) | Pillars A + B + C across Contracts, Host HTTP/Pen Proxy, Client, Web, Desktop, Mobile | `38857df465e` (2026-12-11, reviewed head) |

## Verification Proofs

- `pnpm --filter @goat2/bot-face test`: 5/5 passed.
- `pnpm --filter @goat2/client-runtime exec vp test run src/goatBot/faceMotion.test.ts src/goatBot/faceHead.test.ts`: 27/27 passed.
- `pnpm --filter @goat2/web exec vitest run src/face/face.test.ts src/bot-home/BotFacePicker.test.tsx src/bot-home/botAvatarApi.test.tsx src/bot-home/NewBot.test.tsx src/bot-home/BotInspector.test.tsx src/bot-home/BotActiveWorkPill.test.tsx src/bot-home/BotChatCleanView.test.tsx src/settings/bot/BotSettings.test.tsx src/hosted/HostedSettingsParity.test.tsx`: 9/9 files, 98/98 passed.
- `pnpm --filter @goat/mobile exec vp test run src/features/goat-bot/GoatBotFace.avatar.test.tsx src/features/goat-bot/GoatBotFace.motion.test.tsx src/features/goat-bot/useMobileGoatBotFace.motion.test.tsx src/features/goat-bot/MobileBotProfileSheet.test.tsx src/features/goat-bot/goatBotSettingsSession.test.ts src/i18n/catalogs.test.ts`: 6/6 files, 42/42 passed.
- `pnpm -r typecheck` / `pnpm --filter @goat2/web typecheck`: exited 0.
- `pnpm check:i18n`: 9 Web locales (9338 keys), 0 missing, 0 problems, 0 hardcoded baseline regressions.
- `pnpm check:ratchets`: all ratchets passed (`0/0` React Compiler bailouts, `260/260` unwired seams, `119669/119680` `host-core-src-lines`).
- `python3 scripts/check-layers.py --manifests`: 54 crates, 0 layer violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Targeted Rust tests: `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` (6/6), `cargo test -p goat2-contracts bot::tests` (4/4), `cargo test -p goat2-host-kit --lib http_guard::tests` (16/16), `cargo test -p goat2-host-ws --lib bot_avatar_http` (2/2, including remote peer proxy + revoked peer denial), `cargo test -p goat2-host-ws --lib peer_http_proxy` (1/1), `cargo test -p goat2-host-ws --lib media_gen_http` (8/8), `cargo test -p goat2-host-core --lib bot::commands` (10/10).
- `playwright test e2e/bot-face-avatar-ux.spec.ts`: 2/2 passed (Light + Dark visual evidence verified).
- Mobile iOS Simulator paired E2E (`GOAT Dev iPhone`, Hermes bytecode v99 built from branch head, paired over Pen 2 to isolated seeded scratch host via `scripts/mobile-paired-e2e.ts --platform ios --open-bot`): booted past splash with 0 JS errors; verified populated GOAT Bot chat, new 16-shape `MobileBotProfileSheet` (`Cat`, `Star`, `Clover`, `Ghost`), and live `Generate with AI` tab discovering both BYOS and BYOK image models over Pen 2.
- Independent pre-PR review (`codex/gpt-6.1-terra` high, `thr_f27defc4483e8f0f33a51fadf7c3f2f2`): Round 1 FAIL (2 P1) -> Round 2 FAIL (2 P1) -> Round 3 **PASS (0 P0, 0 P1, 5 P2 fix-forward, 0 P3)** on `38857df465e`.
- `NOT RUN:` full `cargo test --workspace` (per local Mac targeted-test rule; cross-platform full CI covers workspace); real multi-machine Pen 2 hardware E2E (covered by in-memory duplex `peer_router` + `PeerDialer` integration test).

## Open Gaps (Fix-Forward P2s from Review)

1. `apps/web/src/bot-home/botAvatarApi.ts` & `apps/web/src/media-gen/useMediaFileSrc.ts`: add per-request generation guard so an older slow load resolving `null` cannot overwrite a newer reconnect load's blob URL.
2. `apps/web/src/face/BotFaceV1.tsx`: reset `failedImage` on peer/connection recovery so transient remote avatar outages recover without remount.
3. `apps/web/src/bot-home/BotFacePicker.tsx`: distinguish capability-fetch network errors from "no model configured" and expose an inline Retry action.
4. `apps/web/src/bot-home/NewBot.tsx`: read preserved Media Studio draft non-destructively during render and clear it inside commit/effect instead of during initializer.
5. `apps/mobile/src/features/goat-bot/MobileBotRosterView.tsx`: wire measured visibility + motion arbiter for member rows (currently `motion={null}`).
