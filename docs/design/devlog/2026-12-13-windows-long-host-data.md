# Windows host startup with a long data directory

- Plan · Exercise the signed Windows x64 Nightly installer with a cut transfer and a long data directory. Track the host startup defect in #5782.
- Audit · On `41e5670357fad55acd4e924e289dfd165220ade7`, the host opened `cards.sqlite` in two short controls and exited with SQLITE_CANTOPEN in two ordinary absolute data roots beyond MAX_PATH. Supplying the same shape of path in verbatim form let the packaged host announce readiness.
- Build · After applying the data-directory ACL in `crates/goat2-host-kit/src/data_dir.rs`, use the canonical Windows path for storage when the root would leave less than 65 UTF-16 units for child paths. Keep the configured path in the startup record and health response, which Windows service management compares against its registered path.
- Check · On the packaged release, ordinary 234- and 298-unit paths through a junction both failed. With a verbatim path through the same junction, the host started and wrote the scheduled-task database at both lengths. The two Windows regressions in `crates/goat2-host/tests/serve_first.rs` cover database reopen and verification through the registered junction.
- Review · The junction fixture strips inherited host credentials before starting its Windows helper and disables cmd AutoRun.
- NOT RUN: Local Rust build and test execution under the Windows QA toolchain exception. Fast CI cross-checks the Windows test targets.
