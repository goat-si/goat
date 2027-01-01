# Who may use the built-in browser and phones

## Goal
A run of the owner keeps the built-in browser and phones whoever started it and whoever speaks into it.
Nothing is refused and no approval opens because of a steer, a worker's or another machine's report or a
channel message. Stop, Pause, Take over, CAPTCHA, locked and secret screens and blocked sites still hold.

## Baseline & Audit Evidence
goat2 `aee688e6c9`, read on 2027-01-01. Paths are under `crates/`. No gate of these two surfaces reads who started or steered a run.
One call was refused because of a steer: see Decisions.

| Surface | What decides | Origin read |
|---|---|---|
| `screen.run` | the calling run is active, not stopping, no emergency stop, skill on (`goat2-host-mcp-dispatch/src/core/mcp_ops/screen_run.rs:18-130`, `goat2-host-core/src/core/tool_access.rs:58`). A steer keeps the run id. | no |
| Open, use, evaluate in GOAT browser | goes straight to the browser (`goat2-host-screen/src/screen/engines/port/open.rs:161`, `port/tab_port.rs:190`) | no |
| Automatic engine choice | Chrome and Aside are skipped when refused, and GOAT browser opens the tab (`port/open.rs:135`) | only to choose |
| Claim a tab the person opened | the claiming run has not ended (`goat2-host-screen/src/screen/relay.rs:431`) | no |
| Mention of a tab | a mention by the person is passed on as consent, which also opens a tab the person holds. Without it the desktop app refuses a held tab and allows any other (`apps/desktop/src/preview/automation/AutomationPersonTabs.ts:172`) | only to add consent |
| `code.run` | a code cell gets no mentions and no claiming run, so a claim of a person's tab is refused there in every run. Use `screen.run`. | no |
| `device.*` | skill, project of the thread, device access setting, pause (`goat2-host-mcp-dispatch/src/mcp/device_dispatch.rs:180`) | no |
| `screen.phone()` | emergency stop, device support, access setting, device opened, pause, read-only (`goat2-host-ports/src/phone_policy.rs:47-120`) | no |
| A person touching the phone | agent input is refused for 0.75 to 3 seconds with a time to retry, then until the agent looks again (`screen/phone_engine_collab.rs:19-31`) | no |
| Phones of another machine | remote access setting, physical phone switch (`screen/phone_remote_owner.rs:96`) | no |

## Decisions
- No authorization gate changed, because none of them refused a steer or an outside input. A host test now holds that.
- Every message numbers its mentions from `tab_1`. After a steer with a mention of its own, `screen.tab({ mentionId })` was refused, also
  with the `tabId` beside it. Now the `tabId` decides. An id alone is still refused when it means two tabs, because a guess could act on
  the wrong tab of the person, and the answer names both tab ids.
- The next step of `chrome_access_refused` no longer asks for an owner-authorized run (coordinator, 2027-01-01). It names the
  causes left under the new rule. The rule itself is in `chrome_authorizer.rs` and belongs to PERM-1, so PERM-1 should land first
  or in the same train. Until then the text is ahead of the code.

## Verification Proofs
- `input_origins` drives a whole host: seven kinds of sender start a run, then each steers into an owner's thread, the owner's bot
  and a thread another machine launched. The threads run in the mode that asks most, the bot in its own. Every call lands and no request
  opens. A stopping run is refused. The phone is a stand-in behind the host's real access policy, so control leases are not covered.
- Two temporary gates, one on runs without a person and one on steered runs, each failed it. Without them it passes.
- The mention test failed before the fix and passes after it.
- An independent review of `6340c8ef8f` found no P0 or P1. It found the mention refusal and errors in this entry, fixed since.

## Open Gaps
- Done on a CAPTCHA wakes the run as the host, and no longer as the person, when something other than the person spoke into it
  (`goat2-host-screen/src/screen/handoff_lease.rs:81`, `:424`). The built-in browser and phones do not read that. Chrome and desktop apps
  do, so PERM-1 and PERM-2 should accept an `answer:` wake of a CAPTCHA card.
- Mention ids that differ between the messages of a run would end the refusal of an id alone. That is a change in the composer.
- `fillSecret` stays refused in a thread another machine launched. That is the Vault's own rule
  (`goat2-host-core/src/bot/capabilities.rs:17`) and was left alone.
- NOT RUN: a real phone, a real browser, the packaged app.
