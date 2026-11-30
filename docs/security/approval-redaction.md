# Approval text redaction

Owner-accepted residual: **approval text scrubbing covers host-held values only**. The host replaces exact values registered with its approval registry in approval summaries, prompts, reasons, labels and warnings before publishing and writing them. Registration is ordered with publication; issuers must keep the registration guard while their values are live. The screen-token issuer does not exist in this checkout, so its registration seam is not wired.

The registry is process-wide: an active registered value is also redacted in another thread's approval if it occurs there. This can over-redact; it does not add a permission check or block the approval.

P3-V `SecretRequests` is currently a standalone service and does not register its values with the host. Legacy references and files outside the host data directory are not inventoried or invalidated. The owner accepted this best-effort boundary and directed that approvals not be blocked by missing registry data. Do not represent the scrubber as covering those values.
