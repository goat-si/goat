# R2 057: one Chromium resolver and cache for html_render, the browser helper and the screen probe

## Goal
html.preview (html_render), the headless browser helper (`apps/browser-helper`) and the host's helper readiness
probe read the same overrides, the same candidate list and the same `chrome-headless-shell` cache folder, so
html_render does not download a second 128 MB shell when the helper's cache override, the helper's executable
override or an installed Chrome-family browser already covers it, and readiness agrees with what the helper finds.
Bounded: the helper keeps Playwright first and accepts any cached version; html_render keeps the pin (see Decisions).

## Baseline & Audit Evidence
Baseline `origin/goat2` 124cbe6f2 (2026-12-07). Findings inferred from code at that commit.

- html_render resolver: `crates/goat2-host-assets/src/html_render/browser_install.rs:166` (`executable`) checked its
  own `system_browser` (:107: macOS Chrome/Chromium, Windows Chrome, PATH names), then the pinned
  `<data>/tools/chrome-headless-shell/<platform>/157.0.8103.78`, else downloaded it. It ignored
  `GOAT2_CHROME_HEADLESS_SHELL_DIR` and `GOAT2_BROWSER_HELPER_EXECUTABLE`; install state was keyed by data dir (:184-217).
- Screen probe: `crates/goat2-host-screen/src/screen/browser_helper.rs:279` (`has_browser_binary`) with its own system
  list (:638, fixed paths only), platform table (:685) and cache scan (:715).
- Helper (TS): `apps/browser-helper/src/browserDiscovery.ts:270`, order env -> Playwright -> system -> GOAT cache. Its
  Windows list lacked Chromium and Brave (in the probe's list), and it had no PATH lookup (in html_render's list).
- Host wiring: `crates/goat2-host/src/server.rs:536` calls `with_default_data_dir`; the client forwards the root to the
  helper as `GOAT2_CHROME_HEADLESS_SHELL_DIR` (`browser_helper.rs:1290`).
- Duplication: (1) with the cache override set, html_render downloaded into `<data>/tools` while the helper read the
  override (two caches); (2) html_render downloaded although the helper's explicit executable existed; (3) three
  candidate lists disagreed, so readiness could say ready while the helper refused.

Plan audit (Terra xhigh, 2026-12-08): P1 pruning while a helper Chrome may run from the old folder; P1 adding
Playwright to html_render breaks its sandbox/AppArmor guidance; P1 the Rust/TS lists must match; P2 key install state
by cache root, normalize relative overrides, keep the data-dir root as a fallback, do not call a name check "verified".

## Decisions
- `goat2_host_kit::chromium` (`crates/goat2-host-kit/src/chromium.rs`, layer 1, std only, no new dependency):
  `PINNED_VERSION`, `shell_platform`, `cache_roots` (override first, then `<data>/tools/chrome-headless-shell`, both
  absolute, deduplicated), `pinned_shell`, `cached_shell` (pin first, then newest; no symlinks, contained in the root),
  `system_candidates`/`system_browser` (one list: fixed per-OS paths, then names in absolute PATH folders). The download
  and unzip stay in goat2-host-assets (they need reqwest and zip).
- html_render: `GOAT2_BROWSER_HELPER_EXECUTABLE` (missing path = error, as in the helper) -> shared system list -> pinned
  shell in the override root, then the data-dir root -> install into the first root, state keyed by that root.
  html_render does not use Playwright builds (it runs Chrome with its sandbox on; audit P1) and accepts only the pin.
- Screen probe: shared system list and shared cache scan; `with_default_data_dir` forwards the root made absolute.
  Its Playwright scan is unchanged.
- TS helper (Terra worker slice): Windows Chromium and Brave, and the same PATH names, before the GOAT cache.
  `helper_discovery_lists_the_same_fixed_browsers` reads browserDiscovery.ts and fails when the lists drift.
- Pruning superseded versions dropped (audit P1): no reliable cross-process lease shows a version folder is unused.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_r2_057_chromium_cache | R2 lane 057 | this change | see commit (2026-12-08) |

## Verification Proofs
On the branch commit (Linux x86_64):
- Red first: `cached_executable_reads_the_override_root_then_the_data_dir_root` failed to build before the change
  (E0425 `cached_executable` not found); passes after.
- `cargo test -p goat2-host-kit -p goat2-host-assets -p goat2-host-screen --lib` -> 115 / 184 / 281 passed, 0 failed.
- `pnpm --filter @goat2/browser-helper typecheck` exit 0; `pnpm --filter @goat2/browser-helper test` -> 20 files, 124 tests passed.
- `cargo clippy -p goat2-host-kit -p goat2-host-assets -p goat2-host-screen --tests --no-deps -- -D warnings` exit 0;
  `cargo check --workspace --tests` exit 0; `cargo fmt --all --check` exit 0.
- `pnpm check:ratchets` pass; `node scripts/check-discipline.ts` 0 findings; `python3 scripts/check-layers.py --manifests` ok.
NOT RUN: macOS and Windows test runs (Windows ordering is covered by an OS-independent unit test); a real download
(`GOAT2_TEST_INSTALL_DIR`, now a cache root) and a real capture (`GOAT2_TEST_CHROME`).

## Open Gaps
Code review round 1 (Terra xhigh, 2026-12-08): P0/P1 none. Its P2s, fixed forward:
- P2: html_render's pinned-shell check follows symlinks (as before this change); the probe and the helper refuse them.
  Next: look up the pin through `chromium::cached_shell`-style no-symlink and containment checks, including the
  completed-install state.
- P2: with an override set, html_render also uses a pinned shell in the data-dir root, while the probe and the helper
  (which gets no `GOAT2_DATA_DIR`) read only the override. Next: probe both roots and forward both to the helper.
- P2: the helper's new PATH lookup accepts any existing path (as its fixed list does); the Rust probe needs a runnable
  file. Next: check regular file and exec bit in the helper.
- P2: the helper splits Windows PATH on `;` without the quote handling of `goat2_engine_api::path_env`. Next: port
  the quote rule and test a quoted folder.
- P2: superseded pinned versions still stay on disk; pruning needs a lease the helper and html_render both honor.
- P2: the helper never starts the download itself; the host could run the shared installer when the helper reports
  `browser_not_installed` (needs a hook from goat2-host into goat2-host-screen).
- P3: the probe's Playwright scan accepts any revision while the helper asks Playwright for its exact one (unchanged).
- P3: the AppArmor guidance names `**/tools/chrome-headless-shell/*/*/`; a cache override elsewhere needs its own profile.
