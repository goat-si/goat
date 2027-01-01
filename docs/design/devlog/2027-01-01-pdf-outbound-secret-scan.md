# PDF Outbound Secret Scan False Positives (#8264)

## Goal

Eliminate false-positive `outbound_upload_secret_blocked` (`query-secret-param`, etc.) refusals on benign PDFs containing compressed binary image streams (`/Subtype /Image`, `/Filter /FlateDecode`, `/DCTDecode`, `/CCITTFaxDecode`, `/RunLengthDecode`, `/LZWDecode`), while preserving and strengthening outbound secret detection across PDF text, link URIs/annotations, metadata, object streams, embedded files, and adversarial/malformed PDFs.

## Baseline & Audit Evidence

- Baseline commit: `6d2304fbcf` (`origin/goat2`, 2027-01-01).
- Reported (#8264, 2027-01-01): 2 of 9 benign PDFs (17.7 MB, 4.2 MB) failed `attachment.deliver` with `outbound_upload_secret_blocked` (`query-secret-param`) at byte offsets inside `/Subtype /Image` `/Filter /FlateDecode` compressed stream payloads; all extracted text and link URIs had zero secret parameters.
- Root cause (`crates/goat2-host-secrets/src/outbound_upload_guard.rs`, `crates/goat2-host-secrets/src/outbound_upload_archive.rs`): PDFs fell through to raw-byte `SecretMatchScope::AllText` chunk scanning, running `query-secret-param` over high-entropy compressed image bytes while not decompressing `FlateDecode` page content streams, `/ObjStm`, or `/EmbeddedFile` payloads.
- Pre-build A-Gate audit (`gpt-6.1-terra`, 2 rounds): required avoiding `goat2-host-kit` transitive deps, dropping best-effort `pdf_text::extract` truncation, narrowing reduced-scope scanning strictly to structurally validated compressed `/Subtype /Image` streams, explicit dispatch/coverage invariants, and real PDF fixture verification.
- C-Gate Security Review R1 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `f92cd7bd2b`): surfaced 7 P1s + 1 P2, all closed in the follow-up commit:
  1. Resolve `/EF`, `/Contents`, `/Metadata`, `/ToUnicode`, `/JS`, `/OpenAction`, `/AA` roles before image exemption and fail closed on conflicts; resolve indirect `/Filespec` filenames (`/F`, `/UF`, `/DOS`, `/Mac`, `/Unix`).
  2. Retain a whole-file `HighConfidenceOnly` pass over all raw PDF bytes plus `HighConfidenceOnly` scans on every intermediate filter stage.
  3. Generation-aware `ObjId = (u64, u16)` + ambiguity tracking across revisions, unresolved `/Filter` fail-closed, and bounded fixpoint closure loop over classic `xref`, `/Type /XRef`, and `/Type /ObjStm`.
  4. Genuine bounded JPEG decoding via `zune-jpeg` (`0.5.15`, already in `Cargo.lock`) in strict mode; remove marker-only `/JPXDecode` exemption and keep full `AllText` scope for `/JPXDecode`.
  5. Bound CMap destination length (`64 B`), font fanout (`8`), retained memory (`64 MiB`), and expanded text bytes; reject duplicate/overlapping/out-of-range `/ObjStm` offsets.
  6. Require strict forward progress and charge `PdfBudget` in CCITT G4/G3 decoding; avoid reference-row scans in horizontal mode.
  7. Preserve ordered Page `/Contents` arrays (`active_font` + text buffers across stream boundaries) and extract/scan `/ActualText`/`/Alt`/`/E` + string operands.
  8. Unify on-disk header probe (`1032 B`) and 128 MiB cap across byte and file entry points.

- C-Gate Security Review R2 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `950a772d32`; verified independently that GdkPixbuf decodes the new 8x8 JPEG fixture): surfaced 5 P1s + P2 notes, all closed in the next commit:
  1. Shared bounded recursive traversal (`build_roles_and_content_plan`) resolving indirect `/Contents` arrays and nested direct `/EF` / role dicts.
  2. Retain ALL revision payloads for same-ID content streams and ToUnicode CMaps (`Vec<...>`) so incremental saves cannot overwrite earlier kerning-split or CMap-encoded text.
  3. Deduplicate shared `/Resources` font maps by indirect `ObjId` (`resource_maps: Vec<...>`, `res_idx: Option<usize>`) under `PdfBudget` instead of cloning per page/stream.
  4. Scope `MAX_FONT_CMAP_FANOUT` (`8`) strictly to actual ambiguity so benign multi-page merges (9+ pages with unique page-local `/F1` ToUnicode maps) pass cleanly.
  5. Introduce `Pv::Ambiguous` for duplicate dictionary keys (inspected for strings/roles, rejected by `resolve_strict` and `has_encrypt_key`) and enforce strict resolution on indirect predictor fields.
  6. Require `decoded_rows == spec.height` for CCITT G4/G3 validation, fix `[0..1024)` header search boundary (`MAX_PDF_HEADER_SEARCH + 5`), and split tests cleanly by owning module (`outbound_upload_pdf_tests.rs`, `outbound_upload_pdf_image_tests.rs`, `outbound_upload_pdf_text_tests.rs`) with full regression coverage.

- C-Gate Security Review R3 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `08a2c5132a`): surfaced 3 remaining P1 areas, all closed in the next commit:
  1. Revision-consistent snapshot reconstruction at every `%%EOF` cutoff (`raw_start <= cutoff`, `all_revs` role/resource resolution) so `A0+B0` / `A1+B0` / `A1+B1` intermediate states are scanned accurately; separate per-CMap `alt_bufs: Vec<String>` so alternate CMap interpretations never interleave.
  2. Preserve explicit empty local font bindings for fonts lacking `/ToUnicode` (e.g. Helvetica `/F1`) so they decode plain text without borrowing unrelated pages' CMaps (verified with 10-page merge test: 9 CMap `/F1` pages + 1 plain Helvetica `/F1` page).
  3. Charge aggregate scanned content-stream bytes (`MAX_PDF_CONTENT_SCAN_BYTES = 128 MiB`) upfront before lexing (covering comment/whitespace-only streams), deduplicate `(stream_offsets, res_idx)` page scans, and bound `BI..ID..EI` inline-image searches to strictly linear time (`MAX_INLINE_IMG_HEADER = 4096` + `no_more_ei` latch).

- C-Gate Security Review R4 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `3472a20037`): surfaced 3 final P1s, all closed in the next commit:
  1. Cap per-`ObjId` revisions (`MAX_OBJ_REVISIONS = 16`), enforce `MAX_PDF_REVISIONS` before planning, and add cycle detection + visited deduplication + `PdfBudget` + fanout cap (`64`) to `resolve_all_dicts` / `collect_refs_recursive`.
  2. Replace `no_more_ei` with a strictly monotonic `ei_scan_from` cursor in `text.rs` so repeated `BI` tokens or non-delimited `EI` substrings can never rescan the stream suffix quadratically.
  3. Bind ToUnicode CMaps to each revision `cutoff` (including active CMap offsets in `seen_page_scans`), and preserve surrounding text runs across alternate CMap interpretations (`AB + (CD | XY) + EF` -> `ABCDEF` and `ABXYEF`, verified with a cross-run mixed-font test).

- C-Gate Security Review R5 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `08fa2dd7f5`): surfaced 2 final P1s, both closed in `074f61ab95`:
  1. Intern active CMap snapshots once per `(res_idx, cutoff)` into compact `u32` IDs (`res_cutoff_sig` + `sig_interner`) with deduplicated offsets and full `PdfBudget` accounting; enforce `MAX_FONT_CMAP_FANOUT` directly inside `collect_tounicode_refs`.
  2. Scan unchanged Form XObjects / remaining streams across every applicable `%%EOF` cutoff via the same deduplicated `(offsets, res_idx, sig_id)` cache (verified with 3-revision Form XObject CMap test), and aggregate inherited `/Parent /Resources` across all parent revisions.

- C-Gate Security Review R6 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `074f61ab95`): surfaced 1 P1 + 1 P2, both closed in `cf059239d1`:
  1. Track Form/stream `/Resources` per `(ObjId, raw_start)` (`stream_rev_res`) and resolve `res_idx` per selected Form revision inside the cutoff loop so revised Form XObjects rebinding `/F1` from Font A to Font B scan with Font B's CMap (verified with `form_rebind_font.pdf` regression test).
  2. Compact interned `offsets` via `shrink_to_fit()` and charge `offsets.capacity() * size_of::<usize>() + 32` in `mod.rs`.

- C-Gate Security Review R7 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `cf059239d1`): surfaced 1 P1, closed in `39b3780b71`:
  1. Replace linear per-candidate stream membership scans for `trailer`, classic `xref`, and `%%EOF` with sorted/merged complementary non-stream spans (`non_stream_spans` + `for_each_match_outside_ranges` in `syntax.rs`) charging `PdfBudget` per outside-range candidate and skipping stream bodies completely.

- C-Gate Security Review R8 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `39b3780b71`): surfaced 1 P1, closed in `61130b7f64`:
  1. Add aggregate `scan_bytes` budget (`MAX_PDF_SCAN_BYTES = 256 MiB`) across `for_each_match_outside_ranges`, `parse_object_at`, `trailer`/`xref` lexing, and `find_endstream_for_indirect_length`; advance `for_each_match_outside_ranges` and `parse_object_at` monotonically past skipped comment/whitespace runs; make `find_endstream_for_indirect_length` comment-aware (`Lexer::skip_ws`) with a monotone `no_endstream_endobj_from` latch.

- C-Gate Security Review R9 (`gpt-6.3-astra`, `REQUEST_CHANGES` on `61130b7f64`): surfaced 2 P1s, both closed in the next commit:
  1. Preserve the pre-parse cursor (`after_ws` / `resume_after_ws`) on failed speculative `parse_value` calls in `trailer` parsing and `parse_object_at` while still charging the full attempted traversal to `PdfBudget::scan_bytes` (verified with `incomplete_trailer_enc.pdf` and `incomplete_obj_lookahead.pdf` regression tests).
  2. Charge `PdfBudget::work` and exact `scan_bytes` inside `parse_obj_header_at` and `next_top_level_obj_header` on both success and failure, and record every probed XRef offset in `parsed_obj_offsets` before probing so invalid overlapping XRef offsets cannot bypass `MAX_PDF_SCAN_BYTES` (verified with whitespace/digit run accounting & exhaustion tests).

## Decisions

1. **Pure scanner accuracy (no one-time human override in this PR)**: Eliminates `#8264` false positives directly (including on mobile) without widening the outbound exfiltration attack surface or adding cross-layer override UI/contracts.
2. **Reuse lockfile codecs only**: Implemented structural PDF inspection across 7 cohesive modules under `crates/goat2-host-secrets/src/outbound_upload_pdf/` (`mod.rs`, `syntax.rs`, `plan.rs`, `text.rs`, `filters.rs`, `image.rs`, `ccitt.rs`) using existing workspace crates `flate2 = "1"` and `zune-jpeg = "0.5"` (already in `Cargo.lock`, +1 dependency edge, 0 new external crates).
3. **Explicit security contract**:
   - **Whole-file + intermediate `HighConfidenceOnly` floor**: Every raw PDF byte and every intermediate filter stage undergoes `HighConfidenceOnly` (PEM keys, Pen identity keys, registered live host secrets, JWTs, prefixed provider tokens).
   - **Full `AllText` coverage**: All non-stream PDF bytes, all decoded literal/hex/UTF-16 strings (including inside `/ObjStm`), all decompressed non-image streams, `/ActualText` marked-content properties, ordered Page `/Contents` & Form XObject text (`Tj`/`TJ`/`'`/`"` with per-font `/ToUnicode` CMaps across every applicable `%%EOF` cutoff), and `/JPXDecode` streams.
   - **Recursive container coverage**: Leading prefix bytes, trailing bytes after `%%EOF`, non-whitespace stream slack, and `/EF` / `/EmbeddedFile` payloads go through `inspect_payload_bytes` under shared depth (`5`) and decompression (`512 MiB`) budgets.
   - **Narrowed `HighConfidenceOnly` exemption**: Strictly limited to genuinely decoded compressed `/Subtype /Image` streams (`FlateDecode`, `DCTDecode` via `zune-jpeg`, `CCITTFaxDecode`, `RunLengthDecode`, `LZWDecode`) with no role conflicts or ambiguous metadata; JPEG `COM`/`APPn`/reserved segments and ICC text tags still undergo `AllText`.
   - **Fail-closed boundaries**: Encrypted PDFs (`/Encrypt`, `/Crypt`), unresolved/ambiguous `/Filter`, role conflicts, corrupt/unterminated streams, unsupported filters (`/JBIG2Decode`), and all budget overruns fail closed.
   - **Known non-goals**: OCR of secrets rasterized into image pixels and custom glyph fonts lacking `/ToUnicode` CMaps are out of scope.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/11fadcbe` | W3 (`#8264`) | Initial structural PDF scanner (R1 reviewed) | `f92cd7bd2b` (2027-01-01) |
| `goat/11fadcbe` | W3 (`#8264`) | R1–R4 P1/P2 security hardening (`outbound_upload_pdf/` modules) | `08fa2dd7f5` (2027-01-01) |
| `goat/11fadcbe` | W3 (`#8264`) | R5 P1 fixes (interned CMap snapshots, Form XObject cutoffs, inherited parent resources) | current HEAD (2027-01-01) |

## Verification Proofs

- Red-first reproduction on unmodified `6d2304fbcf`: `cargo test --locked -p goat2-host-secrets --lib red_first_pdf_8264_repro` -> FAILED with `outbound_upload_secret_blocked` (`query-secret-param`) at byte offset 272 inside `/Subtype /Image` `/Filter /FlateDecode`.
- Green verification on R5-hardened HEAD (recorded after exact commit run):
  - `cargo fmt --check`
  - `cargo clippy --locked -p goat2-host-secrets --all-targets -- -D warnings`
  - `cargo test --locked -p goat2-host-secrets --lib`
  - `node scripts/check-discipline.ts`
  - `python3 scripts/check-layers.py --manifests`
  - `node scripts/check-ratchets.ts`
- `NOT RUN:` full workspace `cargo test --workspace`, repo-wide `vp check` / `vp run -r test` (per Stage 1 lane rules; covered by Stage 2/3 CI train).

## Open Gaps

1. Complete independent C-Gate Security Review R6 on exact HEAD SHA.
2. Open PR against `goat2` with `Fixes #8264` and `ui-screenshot-waived`, watch Stage 1 CI to green, and report `READY_TO_MERGE`.
