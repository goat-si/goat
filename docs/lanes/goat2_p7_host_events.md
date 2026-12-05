# Bot tools and remote dispatch

- S1 adds bot tool limits, refuses starts when the engine cannot enforce them, and interrupts local work on narrowing with `stoppedBy: tools_changed`.
- S1b extends cancellation to remote work, persists pending cancels and retries them, including a stop fallback for older peers.
- S1c fences remote launch registration against tool changes, coordinates peer launch admission with cancellation, and measures missing-binding grace from the cancellation. Bot-owned remote launches require `remote_dispatch.cancel/2`; older machines must be updated. Remote descendant cancels are persisted before a peer acknowledges the cascade. A narrowing persists its remote cancels before changing the profile, and startup reconciles recorded launch-time tools with the current profile. Bot tools are on by default; `GOAT2_BOT_TOOLS=0` disables the editor and the host capability.

Open items: dispatches registered before this capability gate may still reach older peers; their cancels remain pending and are retried because older peers cannot guarantee a held queue or a full cascade. Pre-binding cancellation records are retained so late launches cannot escape a stop; the per-peer limit is 10,000 and exhaustion leaves that peer's further cancels pending. Host changes need the post-merge run on the other OS.
