# Approval and screen identity

GOAT 2 preserves ACP's ordinary command approvals and subagent projections. Unlike the v1 behavior, ACP engines cannot discover or invoke `screen.run` until the bridge supplies trustworthy approval target identity; Codex and Claude retain discovery. The screen runtime is not yet available for any engine.

Owner decision: approval text scrubbing covers host-held values only. Registered values are scrubbed on a best-effort basis before live publication and log writes. Standalone P3-V values, legacy references and files outside the host data directory are not inventoried or invalidated, and this residual does not block approvals. The executable residual test in `crates/goat2-host/tests/core_behaviour.rs` demonstrates this limitation.
