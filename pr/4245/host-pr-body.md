## Summary

This fixes the two host items of #4245 (owner report, Korean UI). The web items are in `goat2_fix_4245_bot_ui`.

5. **The background model falls back when its provider is off.** With Codex turned off, `textGenerationModelSelection` stayed on its default `codex` / `gpt-6-luna`, so title generation and commit / PR text failed. This ports GOAT 1's `resolveTextGenerationRoute` (`crates/goat2-host-core/src/text_generation_route.rs`). The saved model runs when its provider can start and is ready. Otherwise the first ready provider in v1's driver order (codex, claudeAgent, cursor, grok, muse, pi, omo, opencode, antigravity; default instances first) runs its light text model, for example `claude-haiku-5-5`. Thread titles, git text and `HostStatus.gitTextGeneration` all use it. v1's per-project overrides, quota windows and memory purposes have no GOAT 2 fields yet and are not carried (PROVENANCE row).
6. **Wait lines follow the person's language.** The host's 20s progress line and 55s fixed line were English only ("Got your message. I'll start on it…", "Still on it…"). The host has no UI language, and these lines also go to Slack and other channels, so they now follow the script of the person's message (`bot/receipt_lang.rs`): Korean, Japanese, Chinese or Russian. Anything else, including all Latin-script languages, keeps GOAT 1's English lines. A message counts as non-English only when that script makes up at least a fifth of it, so a Korean message with a URL is Korean, and an English message that mentions one Korean name stays English.

## Verification

- Red-first: `cargo test -p goat2-host --test bot_runtime -- wait_lines_follow_the_language` failed with the message text cut from the guard (left: "Still on it. So far I've run a few checks. I'll reply here when it's done.") and passes wired.
- `git_text::tests::live_host_git_action_reaches_engine_factory` now expects PR text to stay ready when the saved provider is missing (the Codex fallback). The old code reports it not ready.
- `cargo test -p goat2-host-core --lib -- receipt_lang text_generation_route git_text bot::guards pool_brain thread_actions::title`: 57 passed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test bot_runtime`: 102 passed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test thread_title`: 18 passed.
- `cargo clippy -p goat2-host-core --all-targets -- -D warnings`: clean.
- `cargo fmt --check -p goat2-host-core -p goat2-host`: clean.
- `pnpm check:ratchets`: exit 0.
- `python3 scripts/check-layers.py --manifests`: ok.
- `node scripts/check-discipline.ts`: 0 findings.

NOT RUN: `cargo test --workspace`, other host test binaries, the packaged app, Windows.

No UI change: the web catalogs are untouched, and only the text of host-written bot lines changes.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed (`docs/PROVENANCE.md`).
- [x] Security-sensitive changes: none (no secrets, sandbox or permissions; the default runtime mode is unchanged).
- [x] Contributor attribution: not applicable.

Refs #4245
