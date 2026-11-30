# CU-SIGN: computer use trusts an ad-hoc signed GOAT bundle (Dev only)

Computer use counts the driver's macOS privacy grants only when the process macOS holds responsible for the host is a GOAT app that the host identified itself (`crates/goat2-host/src/cua/permissions.rs`, `HostTcc`, `signed_bundle_id`, lane P3-U slice 2a): its main executable sits in an `.app` bundle, `codesign --verify --strict` passes on that bundle, the signing identifier equals its `CFBundleIdentifier`, that id is `si.goat.goat2` or `si.goat.goat2.dev`, and the driver reports the same responsible process.

GOAT 2 (Dev) is ad-hoc signed (`scripts/build-dev-app.sh`), so there is no Team ID or designated requirement to pin: a bundle someone else ad-hoc signs under a GOAT bundle id would pass this check if it were the host's own responsible process. The owner accepted this residual for Dev only (2026-11-30).

Before any Nightly or Prod build uses computer use: once GOAT 2 is Developer ID signed, the check must also pin the Team ID and the app's designated requirement (as v1's signed helper does, `apps/desktop/native/computer-use-helper/HostIdentity.swift` @ `25cd07b7ba5`), and Nightly/Prod must refuse an ad-hoc signed bundle. Until then computer use is a Dev feature.
