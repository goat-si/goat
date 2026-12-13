# Windows computer use restart and bound reads

Base `3d207004354c61500655ca3f7f38ad836afaf75c`. Scope is `crates/goat2-host-cua/src/cua/`.

## Plan and audit

- #4090 described GOAT 1 helper verification. GOAT 2 checks permissions via MCP stdio and normally starts an embedded daemon for app calls. Test Windows initialization EOF recovery inside the original deadline, stop confirmation, permanent failure and the first pipe connection after restart. Preserve the pin and all grant and job checks.
- #5972. The pinned Windows archive matched `pin.rs`. Its `describe get_window_state` includes max_elements but omits screenshot_fit, screenshot_format and screenshot_quality. Keep the first request and retry only a rejected capture with those options removed.
- #5973. Retire stale references on unsupported tree reads, keep trusted geometry, deliver static guidance through the public error mapper. No implicit capture or wire change.
- Check fake driver and native Windows paths, crate tests, fmt, Clippy, ratchets, layers and discipline. Independent Astra and Grok reviews before delivery. No merge.
