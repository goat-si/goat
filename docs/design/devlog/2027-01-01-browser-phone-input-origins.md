# Who may use the built-in browser and phones

## Goal
A run of the owner keeps the built-in browser and phones whoever started it and whoever speaks into it.
Nothing is refused and no approval opens because of a steer, a worker's or another machine's report or a
channel message. Stop, Pause, Take over, CAPTCHA, locked and secret screens and blocked sites still hold.

## Baseline & Audit Evidence
goat2 `aee688e6c9`, read on 2027-01-01. Paths are under `crates/`. No gate of these two surfaces reads who sent an input.

| Surface | What decides | Origin read |
|---|---|---|
| `screen.run` | the calling run is active, not stopping, no emergency stop, skill on (`goat2-host-mcp-dispatch/src/core/mcp_ops/screen_run.rs:18-130`, `goat2-host-core/src/core/tool_access.rs:58`). A steer keeps the run id. | no |
| Open, use, evaluate in GOAT browser | goes straight to the browser (`goat2-host-screen/src/screen/engines/port/open.rs:161`, `port/tab_port.rs:190`) | no |
| Automatic engine choice | Chrome and Aside are skipped when refused, and GOAT browser opens the tab (`port/open.rs:135`) | only to choose |
| Claim a tab the person opened | the claiming run has not ended (`goat2-host-screen/src/screen/relay.rs:431`) | no |
| Mention of a tab | a mention by the person is passed on as consent. A claim works without it, and a steer only adds mentions (`screen/binding_hints.rs:206`) | adds, never takes away |
| `code.run` | a code cell gets no mentions and no claiming run, so a claim of a person's tab is refused there in every run. Use `screen.run`. | no |
| `device.*` | skill, project of the thread, device access setting, pause (`goat2-host-mcp-dispatch/src/mcp/device_dispatch.rs:180`) | no |
| `screen.phone()` | emergency stop, device support, access setting, open session, pause, read-only (`goat2-host-ports/src/phone_policy.rs:47-120`) | no |
| A person touching the phone | agent input waits 0.75 to 3 seconds and needs a fresh look, then goes on by itself (`screen/phone_engine_collab.rs:20`) | no |
| Phones of another machine | remote access setting, physical phone switch (`screen/phone_remote_owner.rs:96`) | no |

## Decisions
- No gate changed, because none of them refused a steer or an outside input. A host test now holds that.
- The next step of `chrome_access_refused` no longer asks for an owner-authorized run (coordinator, 2027-01-01). It names the
  causes left under the new rule. The rule itself is in `chrome_authorizer.rs` and belongs to PERM-1, so PERM-1 should land first
  or in the same train. Until then the text is ahead of the code.

## Verification Proofs
- `input_origins` drives a whole host: seven kinds of sender start a run, then each steers into an owner's thread, the owner's bot
  and a thread another machine launched, all in the mode that asks most. Every call lands and no request opens. A stopping run is refused.
- Two temporary gates, one on runs without a person and one on steered runs, each failed it. Without them it passes.

## Open Gaps
- Done on a CAPTCHA wakes the run as the host, and no longer as the person, when something other than the person spoke into it
  (`goat2-host-screen/src/screen/handoff_lease.rs:80`, `:417`). The built-in browser and phones do not read that. Chrome and desktop apps
  do, so PERM-1 and PERM-2 should accept an `answer:` wake of a CAPTCHA card.
- `fillSecret` stays refused in a thread another machine launched. That is the Vault's own rule
  (`goat2-host-core/src/bot/capabilities.rs:17`) and was left alone.
- NOT RUN: a real phone, a real browser, the packaged app.
