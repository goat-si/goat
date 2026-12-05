# Bot tools and remote dispatch

- S1 adds bot tool limits, refuses starts when the engine cannot enforce them, and interrupts local work on narrowing with `stoppedBy: tools_changed`.
- S1b extends cancellation to remote work, persists pending cancels and retries them, including a stop fallback for older peers.
- S1c fences remote launch registration against tool changes, coordinates peer launch admission with cancellation, and measures missing-binding grace from the cancellation. Bot tools are on by default; `GOAT2_BOT_TOOLS=0` disables the editor and the host capability.

Open items: older peers support only repeated stop, so cannot hold their queues or cascade cancellation. Pre-binding cancellation records are retained so late launches cannot escape a stop; at 100,000 records further such cancellations remain pending and need owner intervention. Host changes need the post-merge run on the other OS.
