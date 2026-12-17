# Hub bot settings from a secondary desktop

Base 54d21aee49435ae31f30254ea9dcaeaa8c7c5b51 (#6205). C4, destructive command.

## Plan and audit

- Exercise the real Web channel adapter and reset confirmation through the scoped client. Share the command list with the host capability gate. Leave local requests and phone policy intact.
- The reset handler already exists. Opening the peer decoder alone would bypass the owner checks in `crates/goat2-host-ws/src/ws/remote_settings/chat_tabs.rs:28`. Pin the confirmed bot, device and owner revision, negotiate support, reuse the authenticated chat relay at both ends and recheck after waits before the durable reset begins. Refuse mismatches, expired grants and second hops. Verify the response identity.
- Exercise the UI socket and authenticated peer router with two upgraded desktops. Check only the selected Hub bot changes, including denied and replayed requests. Check generated contracts, clients, host suites, lint, layers and ratchets. Revert the relay and client together to withdraw support. No storage format changes.

## Evidence

- At 14038c15fd the Web adapter returned unavailable, the dialog sent no owner, and the shared client failed the remote capability assertion. The peer decoder rejected the reset as an unsupported settings frame. The upgraded desktop pair rejected the new owner field on the old contract.
- At ba98d0845a the two-host test reached the Hub, removed the planner note, replayed the confirmation once and refused a reset revoked while waiting for the bot lock. A new note survived both the replay and the denied request. The first fixture needed to recreate the directory that a successful wipe removed.
- Test each missing capability at the receiving handler. A closed transport can report an unknown outcome to the sender, which cannot prove a particular authorization error. The paired test covers the transport with a downgraded peer and a revoked grant.
- The shared client, client-runtime and Web selections passed 66, 30 and 36 tests respectively. The generated, pool main status and remote settings contract tests passed 16. Workspace typecheck, Oxlint, format, layers and ratchets passed. Combining owner checks kept host-core at 91,491 of 91,495 lines. No ceiling changed.
- Workspace Clippy with warnings denied found a duplicate argument type re-export on the base. 9c623e73ae names the two router functions explicitly and preserves the shared argument types and test exports. Clippy then passed.
- NOT RUN: external chat provider sign-in, physical-machine UI and hosted CI. The integration fixture uses separate host data homes and authenticated loopback peer delivery.
