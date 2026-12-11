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

- **Layer 3 avatar HTTP surface (`crates/goat2-host-ws/src/bot_avatar_http.rs`)**: mounted on both loopback UI (`lib.rs`) and Pen 2 paired phone (`ws/phone.rs`) routers; `POST /api/bots/avatars` and `POST /api/bots/avatars/from-media` require auth, verify raster magic bytes (PNG/JPEG/WebP/GIF, max 5 MiB), reject symlinks in `<dataDir>/bots/avatars/`, and serve `GET /api/bots/avatars/{filename}` read-only with `X-Content-Type-Options: nosniff` and `Content-Security-Policy: default-src 'none'; sandbox`.
- **Zero `goat2-host-core` ratchet growth**: removing the main-bot face immutability guard yields `-11` production lines (`119669 / 119680`), `+0` fields, `+0` locks, `+0` internal crate dependencies.
- **React Compiler cleanliness**: `apps/web/src/bot-home/BotFacePicker.tsx` avoids `try/finally` blocks so `react-compiler-bailouts` remains `0 / 0`.
- **Color swatch selection styling**: `.bh-face-color-swatch` and `.bh-face-shape-btn` use `[aria-pressed="true"]` instead of `data-selected="true"` so the global list-row `[data-selected="true"]` background rule in `apps/web/src/app.css` does not override active swatch fills.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat2_feat-bot-face-animations-ai-avatar-ux` | Lead (`gemini-4-neon`) | Pillars A + B + C across Contracts, Host HTTP, Client, Web, Desktop, Mobile | Pending commit (2026-12-11) |

## Verification Proofs

- `pnpm --filter @goat2/bot-face test`: 5/5 passed.
- `pnpm --filter @goat2/client-runtime exec vp test run src/goatBot/faceMotion.test.ts src/goatBot/faceHead.test.ts`: 27/27 passed.
- `pnpm --filter @goat2/web exec vitest run src/face/face.test.ts src/bot-home/BotFacePicker.test.tsx src/bot-home/NewBot.test.tsx src/bot-home/BotInspector.test.tsx src/bot-home/BotActiveWorkPill.test.tsx src/bot-home/BotChatCleanView.test.tsx src/settings/bot/BotSettings.test.tsx`: 7/7 files, 88/88 passed.
- `pnpm --filter @goat/mobile exec vp test run src/features/goat-bot/GoatBotFace.avatar.test.tsx src/features/goat-bot/GoatBotFace.motion.test.tsx src/features/goat-bot/useMobileGoatBotFace.motion.test.tsx src/features/goat-bot/MobileBotProfileSheet.test.tsx src/features/goat-bot/goatBotSettingsSession.test.ts src/i18n/catalogs.test.ts`: 6/6 files, 42/42 passed.
- `pnpm -r typecheck`: all 16 workspace packages exited 0.
- `pnpm check:i18n`: 9 Web locales (9338 keys), 0 missing, 0 hardcoded baseline regressions.
- `pnpm check:ratchets`: all ratchets passed (`0/0` React Compiler bailouts, `260/260` unwired seams, `119669/119680` `host-core-src-lines`).
- `python3 scripts/check-layers.py --manifests`: 54 crates, 0 layer violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6/6 passed; `cargo test -p goat2-contracts bot::tests`: 4/4 passed; `cargo test -p goat2-host-kit --lib http_guard::tests`: 16/16 passed; `cargo test -p goat2-host-ws --lib bot_avatar_http`: 1/1 passed; `cargo test -p goat2-host-core --lib bot::commands`: 10/10 passed.
- `playwright test e2e/bot-face-avatar-ux.spec.ts`: 2/2 passed (Light + Dark visual evidence verified).
- Mobile iOS Simulator paired E2E (`GOAT Dev iPhone`, Hermes bytecode v99 built from branch head, paired over Pen 2 to isolated seeded scratch host via `scripts/mobile-paired-e2e.ts --platform ios --open-bot`): booted past splash with 0 JS errors; verified populated GOAT Bot chat, new 16-shape `MobileBotProfileSheet` (`Cat`, `Star`, `Clover`, `Ghost`), and live `Generate with AI` tab discovering both BYOS (`Codex CLI Image`, `Antigravity CLI Image`) and BYOK (`gemini-3-pro-image-preview`) image models over Pen 2.
- `NOT RUN:` full `cargo test --workspace` (per local Mac targeted-test rule; cross-platform full CI covers workspace).

## Open Gaps

- None blocking; ready for independent review and PR publication.
