# GOAT App use in full-access runs

Base: `aee688e6c9e24db7474d63ec19041d42d26e5cf4`.

## Decision (owner, 2027-01-01)

Nothing that arrives in a full-access run, from a person or from outside, takes the control of apps away from it. The
same rule holds for the browser, the Chrome extension, the computer and the phone, in lanes of their own.

## Before

`crates/goat2-host-mcp-dispatch/src/goat_apps.rs` `who()` asked who stands behind the run (`is_inside_run`). One report of
another machine, one channel message or one webhook in the run made its agent count as an outside client. Every app tool
then answered `app_not_available`. A thread launched from the owner's other machine never saw an app.

## After

- `who()` answers `LocalAgent` or `Bot` for a full-access thread of the owner, whoever wrote to its run. That covers
  User and Worker threads, active bots of the local owner, and threads the owner launched from another machine of theirs
  that may start work here.
- `goat_apps.open` and `goat_apps.close` count as using an app, so they pass in the same runs without a card.
- Unchanged: the app's own `localAgent`, `bots` and `externalAcp` switches, all modes other than full access, outside
  clients and the threads they started, channel conversations others than the owner reach, archived bots and bots that are
  not the owner's, the Vault fence, and the webhook and secret rules.
- Unchanged: listing, installing, changing and removing apps still need a run the owner stands behind (`behind_run()`).
- Provenance notes on messages are unchanged. Only the refusal is gone.

## After the security review

- A thread without a link counts by who sent its first message, so an outside client's agent cannot launch or detach its way
  to the owner's apps. When nobody here knows who that was, the run is judged as before (`behind_run()`).
- A machine vouches for a launch only when `agent_of_owner()` finds the owner behind the launching thread
  (`remote_launch.rs`). That also covers the threads of a marked schedule.
- A run of a schedule uses apps when its prompt is the owner's or an agent's of theirs. A schedule that somebody from
  outside made, or gave a new prompt or script, is marked in the schedule store (`outside_origins`) in the same locked
  write, and so is each thread it begins, also after it is deleted. A new prompt of the owner's agent clears the mark.
- An app that the owner bound a secret for keeps the old rule, `behind_run()`. Text from outside must not make it use the
  secret. App secrets are off today, and this has to hold when they come on.
- `goat_apps.open` and `goat_apps.close` keep the check that the run is live, not stopped and not in Plan mode.

## Limits

- A schedule from before this change does not say who made it, so its runs count as the owner's. The store has only the
  model, the mode, the folder and the project of its maker. The log of the thread that made it can name it, but not for a
  call from a code cell or from another machine, and the thread may be gone. So none is marked at the upgrade.
- A schedule that an agent on another machine makes or rewrites here counts as one from outside, because that call does not say who
  stands behind it.
- A launch that a bot, a worker, a fork or a launched thread made on another machine is still judged by its run.
- A machine with an older GOAT still vouches for an outside client's launch until it is updated. That vouch already opened
  this machine's settings to such a launch before this change.
- When the first message of a thread comes from a channel, a webhook or an unknown agent, its runs are judged as before.
- Declining a question and then raising the same run to full access does not keep `goat_apps.open` closed.
