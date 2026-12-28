# Restarting a host the app kept running in the background (#7655)

## Goal

After "Keep Running in Background", the same desktop app can update and restart its host again. An installed background
service, a host started from the CLI and another app's host stay untouched (#7229).

## Baseline & Audit Evidence

Base `6fb06edf2873f2ae57e1abeab07f5c1a3479e655`. Read from code unless marked otherwise.

- `crates/goat2-host-service/src/app_host_lifecycle.rs:68`: a detach writes `owner: service`. `set_owner`
  (`host_process.rs`) copies the rest of the record, so `ownerId` stays.
- `crates/goat2-host/src/server.rs:538`: a host started with owner `service` drops `GOAT2_APP_OWNER_ID` and logs `service`.
  Installed services set that owner in their unit. `goat2-host serve` defaults to it, and `goat2 host restart` starts `serve`
  with a scrubbed environment. Only an explicit `GOAT2_HOST_OWNER=app` makes `serve` app-owned (`config.rs:181`). The app
  already counted such a host as its own before this change, and still does.
- `apps/desktop/src/hostOwnership.ts:119`: the proof refused every `service` record before it looked at the app id.
- `POST /lifecycle/stop-if-idle` with `x-goat-explicit-stop: 1` is accepted from every owner since `a959804146` (#7250), first
  shipped in `nightly.20261224.4` (observed with `git merge-base --is-ancestor`).
- The desktop quit question is the only caller of `POST /lifecycle/detach` in the repository (observed with a search).

## Decisions

- The origin of a host is what its start recorded: ownerId, owner log line, pid, identity, instance. `owner` says only whether
  it outlives the app. The desktop proof keeps every check and now requires `/health` to name the same owner as `host.json`.
- The app sends the existing explicit idle stop to a detached host. No new route and no reattach: hosts that already run
  detached can be replaced without a restart, and the host keeps ignoring its closed stdin. The host still decides idle.
- The explicit form does not compare versions on the host. The desktop does before it sends the stop.
- The "Update the host service" banner is not shown for such a host, since there is no service to update.
- Review round 1 (P1): the idle stop did not count a running provider install or removal, for app-owned hosts too. The app
  sends that stop by itself, so it could leave a runtime half installed. The host now counts it as work and admits no new one
  once it accepts the stop (`crates/goat2-host-core/src/lifecycle.rs`, `stop_if_idle_fenced`).

## Verification Proofs

See the pull request for the commands and results on the final commit.

## Remaining Work

- A detached host from before `nightly.20261224.4` refuses the idle stop. `goat2 host restart` or a reboot ends it.
- Hosts from before this change do not count a running install in their idle stop, detached or not.
- A host that `goat2 host restart` started belongs to the CLI, so the app still refuses to replace it.
- Windows: the process group of an attached host cannot be proven, so the app refuses as before.
