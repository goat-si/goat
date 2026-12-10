# Security and parity spot-check fixes (#5112, #5113, #5115, #5123)

## Goal
Close the P0 and five P1 findings from the comparative security/parity spot-check of #5112, #5113, #5115 and
#5123: no local AI coding CLI credential or browser secret store is readable through file reads, listings,
media assets or attachments; SVG assets carry an explicit CSP; packaged desktop builds ignore inherited
`NODE_OPTIONS`; Korean search finds NFD text and single-syllable queries; mobile breadcrumbs and the "+" New
terminal sheet work for external paths, machines without chats and `~` folders with spaces.

## Baseline & Audit Evidence
Baseline `goat2` at `bec0cc128d` (2026-12-11). Findings reported by the spot-check (origin thread); each was
confirmed by reading the code at the baseline:
- `crates/goat2-host-assets/src/files/policy.rs` `is_sensitive_path`: no rule for coding CLI credential files;
  browser Cookies / Login Data only under macOS `Library/Application Support`.
- `crates/goat2-host-assets/src/assets/mod.rs` `XML_CSP`: `default-src 'none'; style-src 'unsafe-inline'; sandbox`.
- `apps/desktop/src/inspectorGuard.ts` `stripInspectOptions`: drops `NODE_OPTIONS` only when it names an inspector.
- `crates/goat2-host-search/src/search/rules.rs`: queries NFC-normalized, indexed text not; a one-syllable Hangul
  query has no index term.
- `apps/mobile/src/features/files/filePath.ts` `fileBreadcrumbs`: drops the leading `/` and drive root.
- `apps/mobile/src/features/workspace/NewChatOrTerminalSheet.tsx`: Open terminal disabled with 0 chats;
  `packages/goat2-client/src/mobileTerminalSheet.ts` `homeRelativeCd` refuses `~/` paths with spaces.

## Decisions
- Credential files (`.codex/auth.json`, `.claude/.credentials.json`, `.gemini/oauth_creds.json`,
  `.gemini/antigravity*/…-oauth-token`, `.local/share/opencode/auth.json`) are blocked for every access purpose
  wherever they appear; `.cursor` and `.grok` directories only directly inside a home folder (the standard
  layouts, plus the account home from `HOME`/`USERPROFILE` as written and canonicalized), so a project's own
  `.cursor/` stays readable (lead, after review round 1).
- Browser stores: Chromium-family and Firefox profile roots on Windows, Linux and macOS, including SQLite
  `-wal`/`-journal`/`-shm` sidecars (review round 1). `Local State` and `Web Data` stay blocked anywhere
  under macOS Application Support: other Chromium-based apps keep their cookie key there (lead).
- Packaged builds without the debugging opt-in drop `NODE_OPTIONS` entirely; unpackaged runs and debugging builds
  keep the inspector-only rule (lead).
- Search schema 6 -> 7 so existing caches rebuild from the thread logs with NFC text; the single-syllable scan
  filters by thread, time and role before its 10,000-row cap and reports truncation (worker B, lead after review).
- An empty machine gets an empty backing chat (`goat2-folder:<folder>`); for `~` the chat folder is `/`, as the
  bot default already does, and the terminal runs `cd ~/'…'` (worker C). POSIX hosts only; see Open Gaps.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/08e4fd8e` | Opus lead on mac-studio, three gpt-6.1-terra (high) workers, one gpt-6.1-terra (high) reviewer | all six fixes | see the PR head (2026-12-11) |

## Verification Proofs
RED first, observed on this branch (old code with the new tests):
- policy: `cargo test -p goat2-host-assets --lib -- policy::tests xml_csp_regression` -> 3 failed
  (`coding_credentials_are_blocked_for_every_purpose`, `browser_profile_secrets_are_blocked`,
  `xml_csp_directives_are_explicit_and_sandboxed`: "incorrect CSP directive: img-src"); sidecars: 1 failed
  (`Cookies-wal` unblocked).
- desktop: `node --test src/inspectorGuard.test.ts` -> 2 failed (a stock Node child printed `hook-loaded`).
- search: `cargo test -p goat2-host-search korean_` -> 5 failed (worker B); filtered cap: 1 failed (left 0, right 1).
- mobile: filePath / NewChatOrTerminalSheet -> 5 failed; mobileTerminalSheet -> 1 failed (worker C).
GREEN on the final head: cargo fmt --check; cargo clippy -p goat2-host-assets -p goat2-host-search --all-targets
-D warnings; cargo test -p goat2-host-assets -p goat2-host-search (238+17 and 101 passed); inspectorGuard 13/13;
mobile filePath + NewChatOrTerminalSheet 21/21; @goat2/client mobileTerminalSheet 6/6; pnpm -r typecheck;
check:ratchets; check:parity (0 findings); check:i18n (0 problems); check-discipline (0 findings).
Review: gpt-6.1-terra (high) round 1 -> 2 P1 (fixed), round 2 -> none.
NOT RUN: Linux and Windows runs of the policy tests (`#[cfg(windows)]` case unexercised); the ignored FSEvents
test in goat2-host-assets; a live paired mobile run on this Mac (no Xcode on mac-studio; simulator evidence is
taken on another Mac for the PR).

## Open Gaps
1. P2: the empty-machine `~` terminal flow assumes a POSIX host (`/` and `cd`); a Windows host needs its own
   home and shell strategy.
2. P3: other browsers (Vivaldi, Opera, Flatpak/Snap profile roots) are not listed.
