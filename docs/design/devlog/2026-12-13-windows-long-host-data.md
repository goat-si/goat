# Windows host startup with a long data directory

- Plan · Exercise the signed Windows x64 Nightly installer with a cut transfer and a long data directory. Track the host startup defect in #5782.
- Audit · On `41e5670357fad55acd4e924e289dfd165220ade7`, the host opened `cards.sqlite` in two short controls and exited with SQLITE_CANTOPEN in two ordinary absolute data roots beyond MAX_PATH. Supplying the same shape of path in verbatim form let the packaged host announce readiness.
- Build · After applying the data-directory ACL, server startup resolves a Windows path to its verbatim form when it approaches MAX_PATH, leaving room for SQLite WAL filenames. This opens the existing databases in place and uses the same directory for the store lock and health record. The Windows regression starts twice with an ordinary long absolute path and checks that cards, search and the host generation survive the restart.
- NOT RUN: Local Rust build and tests under the Windows QA toolchain exception. Fast CI covers Rust verification.
