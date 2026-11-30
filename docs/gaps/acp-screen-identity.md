# ACP screen approval identity

ACP engines cannot discover or call `screen.run` until the MCP bridge or provider supplies a trustworthy target tool identity to pending approvals. The bridge-side follow-up is to attach that identity to each pending approval and test partial and contradictory updates before enabling screen cells for that engine. Codex and Claude retain screen discovery; the screen runtime itself is not yet attached.

The Pi SDK extension's browser and screen-code instructions follow MCP discovery of `goat_screen_run`. A synthetic MCP catalog test covers both capability states; a real Pi runtime test remains outstanding.

Approval text scrubbing covers host-held values only. The host has an exact-value registry and a typed registration seam for a future per-turn screen-token issuer; no issuer is wired yet. P3-V `SecretRequests` is currently standalone and is not connected to this host registry. Legacy references and files outside the host data directory are not inventoried or invalidated. The owner accepted that residual; it must not block approvals. The executable `standalone_p3v_value_is_an_explicit_approval_scrubbing_residual` test keeps this boundary visible.
