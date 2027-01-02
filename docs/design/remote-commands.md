# Remote commands (R-L2 S6b, 2026-12-01)

> Status 2027-01-02: section 1 shipped. Section 2 was not built: only the wire types exist
> (`crates/goat2-contracts/src/peer.rs`, `placement.start/1`), no host sends, receives or advertises them, and a start on
> another machine goes through `ui_start_remote` (`crates/goat2-host-core/src/mcp/remote_dispatch/ui_start.rs`).

## 1. Opening machines and interest

Only UI connections contribute interest. `open_machine` and `set_machine_interest` fold each
connection's interests by maximum level: focus > visible > summary. Include the two most recently
opened machines. Resolve device IDs to node IDs through Bindings and feed those node IDs to R-D's
MeshParts wanted watch. An unbound device returns `machine_not_found`. Until the wanted API lands,
return `not_available` behind a switch.

## 2. Placed remote thread starts

`start_thread{machine}` uses R-H placement. The placer checks the target's `placement.start/1`
MeshHello capability before PlacementResolve; if absent, return local `not_available`. An existing
attempt stays pinned to its target if that target loses the capability. For each attempt, send
`placement_start` on the Pen peer stream with a request ID, placement key and
the control record's `payload_json` byte for byte as a JSON string. The sender's identity comes
from the Pen session, never the frame. Target rows are keyed by the PlacementKey under the target's
own control lineage.

The target's `admit_and_start` hook takes the key, placer node ID from the session, payload bytes
and start operation. It reads the lineage locally and owns lineage, visibility and digest checks.
Record or payload
digest mismatch is `conflicting`; if the control view cannot yet see the attempt, return `pending`.
The target joins for about 20 seconds before returning pending; the placer deadline is 30 seconds.
Deadline or stream loss is placer-local `NoAnswer`, never a refusal. Other answers represent a
started or fenced/not-started row, admission refusal, store unavailability, or stream resource
exhaustion. A target ceiling applies and never exceeds what the placer asked for. Preserve origin
attribution from the authenticated session and log IDs only, never payloads.

Lane E: the UI router never decodes PeerFrame. Return typed `pending` or `resource_exhausted` for
those conditions, not `bad_frame`.

R-D: keep a wanted handle for the request's life; answers use their own bounded queue, never the
cards drop path; WsConn routes PeerFrame before HostFrame decoding.

**Open owner question:** Should PlaceStart default on for members of the same mesh and channel,
with a host setting to turn it off? S6c waits for the answer.
