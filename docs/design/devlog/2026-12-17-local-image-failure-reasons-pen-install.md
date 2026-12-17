# Local image failure reasons (#6025) and the Pen 2 install path (#5553)

Audited against `a59ce1f4d4c711c0b71adca072d9286b55023298`.

## #6025: name why a local image cannot show

#6201 passed known host file failure tags to the chat fallback, so a missing file and a restricted path already read
differently. The host still folded two more causes into `workspace_path_outside_root`:
`crates/goat2-host-assets/src/assets/host_media.rs` mapped `HostMediaReject::TooLarge` and `HostMediaReject::Unsupported`
(an empty file, or bytes that do not match a media extension) to the outside refusal, so an oversized screenshot or an
HTML page saved as `.png` showed "Access to this path is restricted."

- `FileFailure` gains `too_large` and `unsupported_media` (`failed_precondition`). They are produced only after a path
  passed every policy check (sensitive paths, GOAT data, network roots, other threads' folders), so they reveal nothing a
  refused path hides; `deleted_on_disk` already answers for a missing allowed path.
- A file whose extension is not a media type GOAT serves (`HostMediaReject::NotMedia`) keeps the outside refusal, so a
  thread-named download (`thread_referenced.rs`) keeps its own reasons. When that fallback refuses a media-extension file,
  the media reason stands.
- The web keeps the two tags (`apps/web/src/assets/assetUrls.ts`) and words them (`apps/web/src/files/fileReadError.ts`,
  new `files.readError.unsupportedMedia` in nine locales; `too_large` reuses `files.readError.tooLarge`).
- Four closure matrix cases (`html.png`, `empty.png`, `fake.svg`) and the thread's own fake brain PNG in
  `crates/goat2-host/tests/workspace_files.rs` pinned the folded tag; each is still refused and never served, now as
  `unsupported_media`.

GOAT 1 at `916b5ccc1b2` adds a detail to "Image unavailable" only for missing file access
(`apps/web/src/components/chat/ChatMarkdownMedia.tsx:602`) and an unreachable remote (`:681`); it never names an
oversized or mislabeled file.

## #5553: the documented Pen 2 installer is not served

`https://goat2-pen-relay.pos090001.workers.dev` answered `/healthz` 200 and 404 for `/install.sh`, `/install.ps1` and
`/dl/` on 2026-12-17. `install-goat2-server.sh` and `.ps1` on `goat-si/goat2-releases` `main` answered 200 and install
`goat2-pen` with `goat2-host` (and a `goat2-pen` launcher when that name is free); only `feeds/host-nightly.json` is
published, so the channel is named. `pen/README.md` now leads with that path and keeps the relay installer as build
output that is not deployed yet.

## Evidence

- Red first: `host_media_refusals_name_the_reason` failed with `workspace_path_outside_root` for `page.png`; the web test
  "tells a missing, restricted, oversized and non-image local file apart" failed with only "Image unavailable: Photo".
- `cargo test -p goat2-host-assets` (294 + 12 + 6), `cargo test -p goat2-host-ws --lib` (508),
  `cargo test -p goat2-host --test workspace_files --test remote_panels --test mcp_workspace --test phone_ws
  --test remote_thread_view`, `cargo clippy -p goat2-host-assets --all-targets -- -D warnings`.
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`, oxlint on the changed files, `vitest run src/timeline
  src/files src/components/chat` (171 files, 1089 tests).

Review (gpt-6.3-astra, high) approved with no P0/P1. Fixed before push: README `invite` vs `invite --auto`, the
installers' service default and `--no-service`, wording that no longer calls an unrecognized image format "not an image",
and a web case on a path outside the workspace. Open (P2, fix forward): on Unix an assistant Markdown image link to a
mislabeled external PNG is offered as a thread-referenced download (`thread_referenced.rs`), so the mint succeeds and
the image then fails without a reason; telling preview from download requests needs a request field.

NOT RUN: Windows host (`open_windows_handle_verified`) and a live Pen relay deploy. The invite install lines printed by
`goat2-pen invite` and the desktop's Add machine tab still name the relay installer
(`pen/internal/daemon/shared.go` `DefaultDownloadRelay`) and works once the relay is deployed.
