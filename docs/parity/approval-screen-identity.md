# Approval and screen identity

GOAT 2 preserves ACP's ordinary command approvals and subagent projections. GOAT 1 let any engine that listed the screen skill call `screen.run` and tied an ACP approval to its tool only by call id. GOAT 2 grants screen discovery only to drivers that report trustworthy approval identity (`EngineFactory::screen_approval_identity`); each ACP approval shows its tool (`Tool: server.tool; call id`) or is refused when its sources disagree or a screen call has no complete identity (docs/gaps/acp-screen-identity.md).

Owner decision: approval text scrubbing covers host-held values only. Registered values are scrubbed on a best-effort basis before live publication and log writes. Standalone P3-V values, legacy references and files outside the host data directory are not inventoried or invalidated, and this residual does not block approvals. The executable residual test in `crates/goat2-host/tests/core_behaviour.rs` demonstrates this limitation.
