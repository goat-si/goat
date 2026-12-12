# Windows case-only renames in Uncommitted

## Baseline and evidence

Observed on Windows Server 2022 with Nightly `goat2-v0.1.0-nightly.20261212.3`
at `41e5670357fa`. On NTFS with `core.ignoreCase=true`, the Staged view listed
both paths for a staged case-only rename and Uncommitted returned an empty list.
The failing desktop runs and host result are recorded in
[#5744](https://github.com/goat-si/goat/issues/5744).

## Decision

In `crates/goat2-host-checkpoint/src/checkpoint/capture.rs`, read staged
additions and deletions together. When Git uses case-insensitive names, remove
a staged rename's old spelling from the private index before adding the
destination. The rest of the snapshot still comes from the working tree.
Development branch `devin/windows-5744-case-only-rename` starts from `a55553747e91`.

## Verification

- Observed in a disposable Windows Git repository. The HEAD-seeded index
  retained the old spelling. Removing that entry from the private index
  before staging produced the destination spelling and included an unstaged
  edit, tracked deletion, and untracked file. The real index was byte-identical.
- Added a Windows regression in
  `crates/goat2-host-checkpoint/src/checkpoint/capture_windows_tests.rs`.
- Review of `ae4b35e33511` identified a directory case change with a deleted
  sibling. The Windows Git fixture reproduced `Folder/README.txt`. Clearing
  missing siblings from the private index before staging produced
  `folder/README.txt`, retained the unstaged edit, and left the real index
  byte-identical. The Windows regression covers this sequence.
- NOT RUN: local Rust unit tests and Clippy. The Windows build preflight
  reported missing kache, an unset Cargo rustc-wrapper, and missing OpenSSL
  development metadata. The Windows exception leaves Rust verification to CI.
- NOT RUN: packaged desktop verification of the patch.
