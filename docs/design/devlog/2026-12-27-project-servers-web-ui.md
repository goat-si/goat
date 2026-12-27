# Project servers: web and desktop UI

## Goal

A person sees the local servers that agents started for a project, opens one, reads its output, and restarts, stops,
removes or keeps it. The commands and the host side are on `feat/project-servers-backend` (#7556).

## Baseline & Audit Evidence

Baseline `df8e14e075c` on 2026-12-27. Read in the code:

- `packages/goat2-client/src/hostClient/settings.ts:187-211` already sends all five commands. No screen calls them.
- `crates/goat2-contracts/src/project_server.rs`: a server has `lastUsedAtMs` and no start time.
- `crates/goat2-host-projects/src/project_servers/look.rs`: the host looks at running servers every 10 s and ends those
  past the idle limit unless `keepRunning` is set. `mod.rs` `shutdown`: every server outlives the host.
- `mod.rs` `logs`: the last 64 KiB, redacted. Reading them counts as use. `list` does not.
- `crates/goat2-host-ws/src/ws/phone_policy.rs` at `b40a153ccf8` (the backend's later tip, merged by fast-forward): an owner phone
  or its web session may send the commands. A temporary web session may not.

## Plan

| Need | Contract | Client (`@goat2/client`) | Web state (`project-servers/`) | Screen |
|---|---|---|---|---|
| Host has the feature | `host_status.projectServers` | `projectServers()` flag | `useProjectServers` | nothing shows without it |
| List | `project_server_list` | `listProjectServers` | one feed per project, read every 10 s while visible | `ProjectServersCard` |
| Open | `project_server_action` open | `projectServerAction` | `changeProjectServers` | Open, then the system browser |
| Restart, stop, remove | `project_server_action` | `projectServerAction` | `changeProjectServers` | button and row menu |
| Stop all | `project_server_stop_all` | `stopAllProjectServers` | `changeProjectServers` | card header, two or more active |
| Keep running | `project_server_set_keep_running` | `setProjectServerKeepRunning` | `changeProjectServers` | menu checkbox, mark on the row |
| Logs | `project_server_logs` | `readProjectServerLogs`, `mergeProjectServerLog` | `createProjectServerLog`, every 2 s | `ProjectServerLogs` sheet |
| From a thread | `project_server_list` | as above | the same feed | one row in thread details while a server runs |
| Words | - | - | catalog group `projectServers` | nine languages |
| Demo and tests | the same frames | - | `FakeProjectServers`, `?demo=project-servers` | unit, browser and Playwright |

## Decisions

- No uptime: the contract has no start time, and a time counted from when this window first saw the server would be wrong
  after a reload. The row says when the server was last used, which is also what the idle limit goes by.
- Keep running says what the host does: the server stays up while nobody uses it and after GOAT quits.
- Reading logs counts as use, so the sheet reads only while it is open and the window is visible.
- The hosted web shows the servers too. Only Open is off there and says why: the address is a loopback address of the
  host. A temporary web session, which the host refuses, shows no card.
