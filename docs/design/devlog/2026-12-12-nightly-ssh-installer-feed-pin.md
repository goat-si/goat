# Nightly SSH host prepare: pin the host feed's tag

Base: `14d2b2e48615423a132d3a30c857f9e35d801bbd` (`origin/goat2`).

A live Nightly user joining a machine over Tailscale SSH got `remote installer failed (exit 1): ... curl: (56) The requested URL returned error: 404 / goat2 install: could not resolve latest version`, after several `no such identity: ~/.ssh/id_rsa` lines.

Cause:

- Fleet join over SSH (`crates/goat2-host-core/src/ssh_connect.rs`) sends this build's release source, on Nightly the host feed `https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/host-nightly.json`, and no version.
- `resolve_installer_base_url` (`crates/goat2-host-service/src/update/release.rs`) turns a GitHub raw host feed into `https://github.com/goat-si/goat2-releases/releases/download`. With no version, `scripts/install-goat2-server.sh` (and `.ps1`) then fetch `<base>/latest`, which GitHub does not serve (HTTP 404, checked with curl).
- The fleet updater was not affected: it pins `available_version`, the feed's tag.
- The ssh client's own warnings (missing IdentityFile) went into the error because `format_exec_failure` kept all of stderr.

Decision (pre-build audit, Grok 4.7, NO-GO on the first plan): passing the `.json` feed itself to the remote installer would fix the 404, but the installers then follow the feed's own archive and sums URLs. The POSIX installer does not check `SHA256SUMS.sig` on that path, and neither installer binds the feed's bytes to the signed sums as the local updater does (`release.rs` `verify_signed_sums_once`, #4762). The rewrite stays; the host pins the tag instead, as the fleet updater does.

Change:

- `ssh/host_prepare/checks.rs`: a GitHub raw host feed given with no version (or `latest`) records the feed (`ValidatedRequest::version_feed`).
- `ssh/host_prepare/run.rs`: when an install from that base is needed, the host reads the feed's tag (`SshHostPrepareConfig::release_feed_tag`, default the fleet updater's bounded feed read, `fleet_updater::current_host_feed_tag`) and passes it as `--version` / `-Version`; the installer builds `<base>/<tag>/<asset>` itself. A ready host given no version is left as it is (the feed is not read). An unreadable feed fails the install before anything is staged.
- `ssh/host_prepare/remote.rs`: `format_exec_failure` drops the ssh client's `no such identity:`, `Warning: Identity file ... not accessible` and `Warning: Permanently added` lines, falling back to stdout when nothing else is left.

Verification:

- RED (pin and filter reverted, new config kept): 4 of 7 targeted tests failed (POSIX and Windows Nightly pin, unreadable feed, ssh noise).
- GREEN: `cargo test -p goat2-host-service`; `scripts/test-install-goat2-server.sh` (new section 3b: a releases/download base installs a pinned newest and older tag; without a version it fails with `could not resolve latest version`).
- `cargo fmt --all --check`, `cargo clippy -p goat2-host-service --all-targets --no-deps -- -D warnings`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
- Rust ran with `SDKROOT` set to the 26.5 Command Line Tools SDK for those commands only: the default 27.0 SDK's `libSystem.tbd` names an architecture this machine's linker rejects. No toolchain was changed.

NOT RUN: `install-goat2-server.ps1` itself (no PowerShell here; `host_prepare_windows_tests` checks the command it gets); a live remote join over SSH.

Not in scope (audit P2/P3): the Settings "prepare" RPC sends only the host, so a Nightly UI prepare installs stable; the POSIX directory install does not check `SHA256SUMS.sig`.

Post-build gate (Grok 4.7, continued from the audit): APPROVE, no P0/P1. Followed up in a second commit: test configs use a feed reader that refuses (`no_release_feed_in_tests`), so no test can reach GitHub by forgetting a stub; a feed whose tag is `latest` is refused; tests for `force_upgrade` without a version (pins the feed's tag, `--no-service`) and for a `latest` tag. After it: `cargo test -p goat2-host-service` 613 passed, 1 ignored; clippy and fmt clean. Left as P3: `/health` without a version reports the caller's `None`; an unreadable feed is reported at stage Install.
