# Windows default cwd for global routine runs

## Plan

Fix #5814 at standalone host startup. Unbound routines with no project use the host's default working directory.

## Audit

- Nightly `868bcae59b7c62c678e97236722f6f97f0fc9038` reproduced twice in the Windows x64 desktop. The Claude runs succeeded, and the Local workspace refused the saved `/` path. A project-backed run's workspace loaded in the same instance.
- Reproduced at the packaged-host boundary with `HOME` unset. An absolute scratch `HOME` gave the generated thread a usable workspace.
- GOAT 2 already shares Windows login-profile lookup in `crates/goat2-host-service/src/config.rs`.

## Build

Resolve the default thread cwd alongside the shared profile lookup in host-service configuration. Require a fully qualified Windows path and fall back to the process cwd when the profile is unavailable or invalid. Newly created run threads pick up the corrected path. The host façade only calls the shared helper and stays within its line budget.

## Check

- Focused Windows regression tests cover a normal profile path and a root-only home value.
- NOT RUN: workspace Cargo checks and a patched desktop build on the Windows QA VM. The build preflight reports missing toolchain prerequisites.

## Done

Existing run cards retain the cwd saved at creation. This change applies on new host launches and new run threads.
