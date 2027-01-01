# PDF Outbound Secret Scan False Positives (#8264)

## Goal

Eliminate false-positive `outbound_upload_secret_blocked` (`query-secret-param`, etc.) refusals on benign PDFs containing compressed binary image streams (`/Subtype /Image`, `/Filter /FlateDecode`, `/DCTDecode`, `/JPXDecode`, `/CCITTFaxDecode`, `/RunLengthDecode`, `/LZWDecode`), while preserving and strengthening outbound secret detection across PDF text, link URIs/annotations, metadata, object streams, embedded files, and adversarial/malformed PDFs.

## Baseline & Audit Evidence

- Baseline commit: `6d2304fbcf` (`origin/goat2`, 2027-01-01).
- Reported (#8264, 2027-01-01): 2 of 9 benign PDFs (17.7 MB, 4.2 MB) failed `attachment.deliver` with `outbound_upload_secret_blocked` (`query-secret-param`) at byte offsets inside `/Subtype /Image` `/Filter /FlateDecode` compressed stream payloads; all extracted text and link URIs had zero secret parameters.
- Inferred from reading code (`crates/goat2-host-secrets/src/outbound_upload_guard.rs:479-555`, `crates/goat2-host-secrets/src/outbound_upload_archive.rs:753-822`): PDFs fell through to raw-byte `SecretMatchScope::AllText` chunk scanning, which ran `query-secret-param` (`packages/secret-redaction/rules.json:61-71`) over high-entropy compressed image stream bytes AND did not decompress `FlateDecode` page content streams, `/ObjStm`, or `/EmbeddedFile` payloads.
- Pre-build A-Gate audit (`gpt-6.1-terra`, 2 rounds):
  - Round 1 highlighted: avoid pulling `goat2-host-kit` transitive deps (`rusqlite`/`axum`), drop best-effort `pdf_text::extract` silent truncation, narrow reduced-scope scanning strictly to structurally validated compressed `/Subtype /Image` streams, define a single explicit dispatch/byte-coverage invariant, and verify against real PDF fixtures.
  - Round 2 required: fail closed on unsupported image filters unless genuinely decoded and inspected under unified limits, state the exact extraction/fail-closed contract without claiming zero blind spots, document the `HighConfidenceOnly` policy boundary on validated image payloads, and prove dispatch/coverage invariants with real and adversarial fixtures.

## Decisions

1. **Pure scanner accuracy (no one-time human override in this PR)**: Fixing structural PDF scanning eliminates the #8264 false positives directly (including on mobile where users cannot easily bypass or move files manually) without widening the outbound exfiltration attack surface or introducing cross-layer override contracts/UI.
2. **Zero new crate dependencies**: Implement structural PDF inspection in `crates/goat2-host-secrets/src/outbound_upload_pdf.rs` and `crates/goat2-host-secrets/src/outbound_upload_pdf_image.rs` using the crate's existing `flate2 = "1"` dependency (no `Cargo.toml` / `Cargo.lock` changes).
3. **Explicit security contract & policy boundary**:
   - **Full `AllText` coverage**: All non-stream PDF bytes (headers, comments, dictionaries, `/Info`, `/Annots`, `/URI`, `/A`, `/JS`, xref, trailers, gaps, incremental revisions), all decoded PDF literal/hex/UTF-16 strings (including inside `/ObjStm`), all decompressed non-image streams (page `/Contents`, `/Subtype /Form`, `/Type /Metadata` XMP, `/ToUnicode`, unlabelled streams), and extracted text from `Tj`/`TJ`/`'`/`"` operators (with kerning-split reconstruction and `/ToUnicode` CMap `beginbfchar`/`beginbfrange` decoding).
   - **Recursive container coverage**: Leading bytes before `%PDF-`, trailing bytes after the last `%%EOF`, non-whitespace stream slack bytes, and decompressed `/Type /EmbeddedFile` payloads go through `inspect_payload_bytes` under shared `depth` (`MAX_ARCHIVE_DEPTH = 5`) and `total_decompressed` (`MAX_ARCHIVE_TOTAL_BYTES = 512 MiB`) budgets; `/Filespec` filenames undergo `check_outbound_upload_filename`.
   - **Narrowed `HighConfidenceOnly` exemption (matches compiled-binary / APK Signing Block policy)**: Strictly limited to structurally validated compressed `/Subtype /Image` streams (`FlateDecode` with streaming RFC 1950 zlib + Adler-32 + exact `height * row_bytes` + PNG/TIFF predictor reversal, `DCTDecode` JPEG with `SOF` dimension match + `COM`/`APPn` `AllText` scan + `SOS..EOI`, `JPXDecode` JP2/J2K with `ihdr`/`SIZ` dimension match + metadata box `AllText` scan, `CCITTFaxDecode` G4/G3 1D decoded scanline verification, `RunLengthDecode`, `LZWDecode`). Validated images still enforce PEM private keys, Pen identity keys, registered live host secrets, JWTs, prefixed provider tokens, and offset-0 embedded-container checks. Uncompressed `/Subtype /Image` streams and any malformed/dimension-mismatched/corrupt image streams are never exempted.
   - **Fail-closed boundaries**: Encrypted PDFs (`/Encrypt`, `/Crypt`), unterminated or corrupt compressed streams, unsupported filters (e.g. `/JBIG2Decode`, unknown filters), and any budget overrun (`>128 MiB` file, object/stream/nesting/filter-stage/work/decompressed-byte/ratio caps) fail closed.
   - **Known non-goals**: OCR of secrets rasterized into image pixels and arbitrary custom glyph fonts lacking `/ToUnicode` CMaps are out of scope.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/11fadcbe` | W3 (`#8264`) | PDF outbound secret scanner + regression tests | pending commits |

## Verification Proofs

- Pending Phase B red-first and Phase C full verification.

## Open Gaps

1. Implement red-first regression tests and structural PDF scanner (`outbound_upload_pdf.rs`, `outbound_upload_pdf_image.rs`).
2. Run targeted `cargo test`, `clippy`, `fmt`, `check-discipline.ts`, `check-ratchets`, and real-PDF fixture verification.
3. Run independent C-Gate security review on exact head SHA and open PR against `goat2` with `Fixes #8264`.
