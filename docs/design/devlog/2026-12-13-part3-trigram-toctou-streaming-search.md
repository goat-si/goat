# 2026-12-13 — PRD Part 3 §2.1 + §2.2: FTS5 Trigram Korean/CJK Search & TOCTOU-Safe Streaming Document Search

- **Base:** `origin/goat2` (`379842683854`)
- **Classes:** §2.1 C3 (FTS5 trigram Korean/CJK + NFC alignment + embedding negative cache), §2.2 C4 (TOCTOU-safe streaming document search)
- **Guardrail:** 0 net lines in `crates/goat2-host-core/src/`

## Audit & Decisions
1. **FTS5 Trigram Korean/CJK & NFC Alignment (§2.1):**
   - `crates/goat2-host-search` (`search.sqlite`) already uses `tokenize = 'trigram remove_diacritics 1'` with `pair_search` for 2-char CJK/Hangul and `is_trigram_table` rebuild protection.
   - Extended 1-char Hangul bounded `INSTR` routing in `crates/goat2-host-search/src/search/rules.rs` to cover all 1-char CJK ideographs/kana (`single_cjk`).
   - Added Unicode NFC normalization to `crates/goat2-thread-store/src/find.rs` (`fold_find_case`) and `apps/web/src/timeline/threadSearchOccurrences.ts` (`foldThreadSearchCase`) so in-thread `Cmd+F` aligns 1:1 with global FTS5 search on macOS APFS NFD Hangul.
   - Added `crates/goat2-host-search/src/search/embedding_fallback.rs` (`EmbeddingUnsupportedCache`: 24h TTL negative cache for HTTP `404`/`405`/`501` keyed by `(provider_id, endpoint_url)`, bounded to 256 entries, with `invalidate_provider` / `invalidate_all`).
   - Added smartcase (`is_smartcase_sensitive` / `smartcase_sensitive`) and UTF-8 boundary-safe context snippet helpers (48 chars before / 128 chars after).
2. **TOCTOU-Safe Streaming Document Search (§2.2):**
   - Added `crates/goat2-host-assets/src/files/search_stream.rs` and `anchored::open_file_in_with_parent_excluding` + `anchored::file_identity`.
   - Replaced eager 1 MiB `read_to_end` in `crates/goat2-host-assets/src/files/search.rs` with bounded `BufReader` line-by-line streaming directly from the validated `File` handle, upfront + late binary NUL-byte detection, cooperative cancellation (`search_contents_cancellable`), `O_NOFOLLOW` / `followSymlinks: false`, fd-based host data-dir exclusion, full-path `AccessPurpose::WorkspaceConfined` sensitive-path checks (root + file), and post-read `(dev, ino)` verification discarding matches on TOCTOU swap.
   - Windows path uses `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS`, `GetFileType == FILE_TYPE_DISK`, `GetFileInformationByHandle` `(dwVolumeSerialNumber, nFileIndexHigh, nFileIndexLow)`, and `GetFinalPathNameByHandleW` handle-bound containment.

## Dual C-Gate Review Findings Addressed
- **Review 1 (`codex` `gpt-6.1-terra` xhigh) + Review 2 (`antigravity` `gemini-4-neon` high):**
  - Fixed P1: Windows `open_validated` / `verify_identity_after_read` now binds containment to the open handle via `GetFinalPathNameByHandleW` + `FILE_TYPE_DISK` and rejects intermediate directory symlinks/junctions.
  - Fixed P1: `policy::is_sensitive_path(..., AccessPurpose::WorkspaceConfined)` now runs on both `&root` (fail-closed `OutsideRoot`) and full `absolute` (plus Windows `final_path`).
  - Fixed P2: Unix `open_file_in_with_parent_excluding` checks `excluded` `(dev, ino)` per directory fd during the `open_dir_at` walk.
  - Fixed P2: Added upfront 16 KiB binary NUL-byte peek + remaining-cap scan on per-file cap stop.
  - Fixed P2: Aligned `apps/web/src/timeline/threadSearchOccurrences.ts` with `.normalize("NFC")`.

## Verification
- `cargo fmt --check`
- `cargo clippy -p goat2-host-search -p goat2-host-assets -p goat2-thread-store --all-targets -- -D warnings`
- `cargo test -p goat2-host-search -p goat2-thread-store -p goat2-host-assets --lib`
- `pnpm run check:ratchets`
- `node scripts/check-discipline.ts origin/goat2 HEAD`
- `NOT RUN:` Windows target compilation (`x86_64-pc-windows-msvc` toolchain not installed on this macOS host; verified via static review and CI).
