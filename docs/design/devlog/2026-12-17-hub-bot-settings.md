# Hub bot settings from a secondary desktop

Base 54d21aee49435ae31f30254ea9dcaeaa8c7c5b51 (#6205). C4, destructive command.

## Plan and audit

- Exercise the real Web channel adapter and reset confirmation through the scoped client. Share the command list with the host capability gate. Leave local requests and phone policy intact.
- The reset handler already exists. Opening the peer decoder alone would bypass the owner checks in `crates/goat2-host-ws/src/ws/remote_settings/chat_tabs.rs:28`. Pin the confirmed bot, device and owner revision, negotiate support, reuse the authenticated chat relay at both ends and recheck after waits before the durable reset begins. Refuse mismatches, expired grants and second hops. Verify the response identity.
- Exercise the UI socket and authenticated peer router with two upgraded desktops. Check only the selected Hub bot changes, including denied and replayed requests. Check generated contracts, clients, host suites, lint, layers and ratchets. Revert the relay and client together to withdraw support. No storage format changes.
