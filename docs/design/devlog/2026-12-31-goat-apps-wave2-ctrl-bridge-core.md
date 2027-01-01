# GOAT Apps Wave 2: owner control and bridges in the host

## Goal

The owner's agents and bots manage apps the way a person does in the window. An app can live on another server or
have no page at all. It gets its secrets from the Vault only at the moment they are used, and a signed webhook of
its server wakes the bot or the thread the owner chose. This entry covers the host. The window is
[Wave 2-Web](https://github.com/goat-si/goat/tree/feat/goat-apps-wave2-sidebar-bridge-web), the base is
[Wave 1](2026-12-31-goat-apps-platform-core.md).

## Baseline & Audit Evidence

- Baseline `005c7ecbbf7` (2026-12-31), the tip of `feat/goat-apps-platform-core`. GOAT 1 has no apps.
- The client this has to match is `ea0c316f8d7` (`apps/web/src/goat-apps/{appsApi,types}.ts`).
- Read from code: the Wave 1 host and that client disagree in seven places, whatever Wave 2 adds.

| # | Client at `ea0c316f8d7` | Host at `005c7ecbbf7` | Now |
|---|---|---|---|
| 1 | `close` sends `appId` and `frameGeneration` | wants `bridgeHandle`, and every app frame had generation 1 | takes the client's form, and a generation names one frame |
| 2 | reads `manifest.remixOf.commitSha` | sends `sha` | `commitSha`, `sha` is still read |
| 3 | refuses a preview without `mcp` | leaves it out when there are no tools | always there |
| 4 | needs `bundleId` in the preview of a level 2 app | not sent | sent, the same id the installed app has |
| 5 | enables a remix without files | refuses it | answers the app with `remix.active` |
| 6 | reads sidebar pages with `fetch` | no CORS on the render route | the shell the page was opened for may read it |
| 7 | writes such a page into its own frame page, whose lockdown removes every child frame | puts each page inside a sealing frame | a page that is read comes without the seal |

## Decisions

The plan was audited three times by a reviewer who did not write it (3 P1, then 1 P1, then PASS). Two entries of
2027-01-01 changed some of it since, and where they differ they are right:
[who may use an app in a full-access run](2027-01-01-goat-app-use-authorization.md) and
[an app belongs to its thread](2027-01-01-goat-apps-own-thread.md). What decides:

- **Secrets and webhooks are off for now.** The owner has not decided yet who may use a bound secret without being asked.
  Until then one gate, `AppVault::refuse_closed`, refuses everything apps do with them, for people and agents alike and
  also for what was bound before.
  - `bind_secret` and `bind_webhook` answer `app_secrets_not_available`. So do the preview and the install of an app that
    declares a secret or a webhook.
  - Every read of a value refuses, and the webhook route answers 404 before it opens the Vault.
  - No setting and no variable turns it on. The constructor that does, `AppVault::with_secrets`, is compiled for tests
    only, so the tests of the feature still run. One test puts the hub that a GOAT starts with on the same store, Vault
    and bindings and expects each of these refusals.
  - Every call to the server of an app carries a secret, so no app reaches a server of its own until then.

  The decisions below describe the feature as it is behind the gate.
- **The author's manifest never changes.** The owner's settings lie over it in what a window sees: the endpoint and the
  list of origins (`set_bridge`), pins, rows and bindings. They are in a table of their own, so an older build still
  opens the file. What protects a secret is checked when the secret is used, because such a build updates an app
  without knowing the table.
- **A binding belongs to a place.** It keeps the slot's target and, for a bearer, the origin it was bound for. If either
  differs at use, the app has no secret. `set_bridge` to another origin unbinds it.
- **Nothing outside without the owner.** `set_bridge` is the network grant. A manifest names public https names only. A
  server on this machine counts only when the owner set it. The caller is the guard of the MCP sign-in: one name
  resolution, pinned, no redirect, no proxy.
- **One webhook check in the repository.** The gateway's constant-time HMAC runs for one endpoint and one request and
  keeps neither. The signed text is `<timestamp>.<body>` when the sender sends a timestamp, else the body, which then
  has to be a JSON object. A delivery that was accepted is remembered only after the thread took it, in the store of the
  apps, so a restart does not forget it.
- **A signed request counts at one webhook.** The signature does not say which one it was made for. Where two webhooks
  share a key, a request that one of them took is refused at the other with 409. GOAT cannot tell a server that means
  both from somebody who passes on what they saw, and this way the server hears of it.
- **Once a request has proven itself, a sender that hangs up changes nothing.** The part from the look at the remembered
  deliveries to the new entry runs in a task of its own, one delivery of a key at a time. Before that, the request ends
  with its sender.
- **Only a proven request leaves a trace.** The key is read and the signature checked first. A request that was not taken
  before then adds one line to the Vault's history, and only after that it wakes somebody. The history holds 16 MB, so a
  line for each forged request would push the real ones out. Requests are checked one at a time for each webhook, and a
  sender that hangs up before its turn waits no longer. Forged ones cost little that way and hold up no other webhook.
  No number of them closes the webhook, because then any stranger could silence it.
- **A webhook speaks for nobody.** Its text reaches the thread in the frame for outside data, as a run of its own that
  no rule counts as a person's. Managing an app from such a run asks with a card, also in full access.
- **One owner.** Bots of the owner and agents of the owner have the same rights (CTRL-1). Two things are outside, see an
  app only with `externalAcp` and manage none:
  - A thread whose lineage the owner does not own, also when it is a bot's, and a thread that a client from outside GOAT
    or another machine started. The mark of such a client is on the thread before its first run, whether the store of the
    external jobs opens or not, and it goes along when a launch has no link or a link is cut. A message from such a thread,
    or from a fork of one, counts as from outside too.
  - A run that somebody outside has a part in: a message of an outside client or a guest of a channel, directly or
    through any number of other threads. The host already had this walk for the per-app card of computer use
    (`app_admission.rs`), and apps now use the same one in every mode. When the owner speaks in that thread again, the run
    is the owner's. For computer use the walk answers as before.
  - A run in which somebody speaks whom the log does not name. That is a scheduled task, a routine, a notice of the board,
    an event of a connector, a question passed on from another thread or a report from another machine. A new kind of
    message is refused until somebody adds it.
  - A run that hears words of which the log does not say whose they are, unless this host remembers them as the owner's.
    There are three kinds: the answer to a question, whether it comes in the middle of a run or starts the next one, the
    edit of a queued message, and the first message of a side chat that an agent opened. The host remembers an answer or an
    edit from the owner's window, and an edit or a side chat from a run that is the owner's by these rules. An answer of an
    agent never counts, because an agent may pass on what somebody outside told it. After a restart nothing is remembered,
    and the answer is no.
  - A run with a follow-up in which the host goes on with the thread's own work (`OWN_WAKES`), or one that began with no
    input like a goal that goes on, unless everything the thread heard before is the owner's. The log does not say which
    run arranged it, and an outsider's run could leave a program behind that speaks up after the owner did. A message of
    the owner into such a run does not change that.

  All of this decides about apps only. `queue.edit` works for every agent that could use it before, also from another
  machine, and the log of a side chat is what it was. The run that such a message starts is refused apps when the words are
  not the owner's. The refusal says that one more message of the owner allows them.

  Two outsiders were let in by the owner before, and stay so. A bot API key that acts as the owner has the owner's
  rights for apps too. A key without that right starts sessions that have no GOAT tools at all.
- **Window events are not part of the mobile contract.** `goat_apps.changed` and `goat_apps.window` go only to the
  windows of this machine, as a type of their own.
- **A Vault value is read for one use.** `resolve_for_app` is the only function that gives one to an app, and writes that
  use into the history first. `inspect_for_app` reads one that stays in the host: to bind it, to check a signature and to
  scrub. `scripts/secret-access.tsv` pins the callers of both. They refuse entries that ask before a use or are never
  shared, logins and cards, and values under 8 bytes. A server gets a value only when it is the site the entry is saved
  for, and a program gets none that is saved for a site. The site of an entry is authenticated with its ciphertext.
- **What an app says is scrubbed.** The values it was given are taken out of results, errors, sidebar rows and the bodies
  of webhooks, raw, escaped, URL-encoded, hex and base64, before anything is cut to length, stored or shown.
- **A call ends.** Program and server have 60 seconds for a whole call, the start included. An answer without a result
  counts as a failure, because nobody can tell then whether the work was done. Once the host is ending no program starts
  any more, also none for a call that is still on its way.
- **A page has an end.** A page may name one file again and again, and it is written into the page each time. All of it
  together may have 64 MiB, twice the largest app, and each file is counted before it is encoded.
- **One session for each app.** The client keeps the MCP session of a server until the server ends it or the address or
  the secret changes. It sends a request twice only when the server says with 404 that the session is gone, because then
  nobody looked at it. After a 400 the next call opens a new session. A call whose answer got lost may have run and is
  not repeated.
- **One tool to manage apps.** `goat_apps.manage` has one action for each request of the window, and
  `goat_apps.<action>` is the same call. The gate runs before the key of the call is taken, so the same call can come
  again once a person answered. A refused call gives its key back, because everything is decided before the first change.
- **What was agreed to is what happens.** The change is described again under the lock of the app. When the words are not
  the same any more, nothing changes and the call is refused with `app_changed`. That also holds for a call that nobody
  was asked about because it changed nothing, such as an install of the version that is there. A folder counts in the
  version it has when it is described. The words name the server, every origin, the slot whose secret goes there or is
  unbound, the whole command of a program, and what an update takes away.
- **An unknown field is refused.** An agent that names another machine or misspells a list would else change something it
  did not mean.

## The wire

`POST /api/apps/rpc/{op}` with the UI token, as `appsApi.ts` at `ea0c316f8d7` sends and reads it. An error is
`{code, message}`. A body may be `{}` or missing where nothing is required.

| Request | Body | Answer |
|---|---|---|
| `preview_local` | `{path}` | `{path, manifest, bundleId, bundleBytes}`, the path as it was sent |
| `install_local` | `{path, bundleId?}` | `{app}`. `bundle_changed` when the folder is not what was previewed |
| `pin_rail` | `{appId, slot: rail or sidebar, pinned}` | `{app}` |
| `set_bridge` | `{appId, remoteMcp?, network: {allowlist}}` | `{app}` |
| `bind_secret` | `{appId, slot, vaultKeyRef}`, null unbinds | `{app}` with the id of the entry, never a value |
| `bind_webhook` | `{appId, hookId, target}`, null unbinds | `{app}` |
| `call_tool` | `{appId, tool, args?}` | `{ok, app, notice, result}`. `ok` is false when the tool says `isError` |

`app` is `InstalledGoatApp` of `types.ts`, with `railPinned`, `sidebarPinned`, `sidebarItems`, `secretBindings` and
`webhookBindings`.

Since 2027-01-01 it also has `revision`. Every change of any app takes the next number, a removal included, and an app
carries the one of its last change. The answers of `list` and `uninstall` carry the newest one, and `open` answers with
`app` as it was when the page was opened. A window shows an answer about an app only when it knows of no later change, so
the order in which answers arrive does not matter. An older host sends no number, and its answers count as they come.
It does not name the rights of an opened page either, so there any change of the addresses loads the page again. The policy
of a page holds the addresses its window was told by `open`, also when the app changes before the page is fetched.

## For authors of a bridge

- The server speaks MCP over Streamable HTTP with `initialize`, and gets `Authorization: Bearer <secret>` with each request.
  A tool has 60 seconds, an answer 1 MiB. Rows for the sidebar go into `_meta["goat/sidebarItems"]` of a result.
- A webhook is `POST /v1/apps/{appId}/{hookId}` with at most 64 KiB and 60 times a minute. One that GOAT could not take
  counts, a repeated one does not. `<name>-Signature` holds the HMAC-SHA256 in hex, with or without `sha256=`. The key is
  the text of the secret as it is shown, a `whsec_` included.
- A server on the same computer sends it to GOAT's own port. A server elsewhere needs the listener for webhooks, which the
  owner opens with `GOAT2_WEBHOOK_LISTEN_ADDR` and publishes, for example with a tunnel. Besides webhooks it answers
  only `/healthz`.
- Send `<name>-Timestamp` in Unix seconds and sign `<timestamp>.<body>`. It may be five minutes old and one minute
  ahead. Without it the body is signed alone and has to be a JSON object with an id of its own, because the same body
  counts as a repetition for 72 hours.
- Send one event to one webhook. The address is not signed, so a second webhook with the same key refuses the same time
  and body with 409 `used_elsewhere`. A name of the webhook in the body makes it another request.
- 200 means taken, with `repeated: true` when it was taken before. 401, 404 and 409 will not change by trying again. 429
  and 503 say in `Retry-After` when to try again.
- A tool of any app can answer with pictures, as an image block of MCP or as a field that holds only a data URL. An agent
  gets them as images, and a line about each where it was. GOAT looks at up to 6 pictures of one answer, PNG or JPEG of
  up to 10 MB and 64 megapixels. From a server the 1 MiB of the whole answer comes first. GOAT makes a picture smaller
  when a side is longer than 2000 pixels. After that one may have 3.7 MB, and all of them 5.5 MB. Instead of a picture
  that is left out the agent reads the reason. An SVG stays in the text as it came.
- The agent gets the pixels as GOAT encoded them. A photo that only its file says to turn arrives unturned. A text that is
  JSON is written again when a picture was in it, and a bare number of more than 64 bits is rounded then.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/goat-apps-wave2-ctrl-bridge-core` | Wave 2-Core | this entry | the last commit, in integration |
| `feat/goat-apps-core-merged` | Wave 2-Core | this entry with integration `9548df53f29` and `goat2` `0bcbb62fd15` | the last commit, for the integration lane |

## Verification Proofs

On macOS with `TMPDIR=/tmp/ga-w2`, at `4698b1336fc` unless the row says otherwise. The integration lane runs clippy and the
full suites on Linux.

| Command | Result |
|---|---|
| `cargo test --locked -p goat2-host --test goat_apps` | 7 passed. After it the file was split, which moves code only. NOT RUN yet at that commit |
| `cargo test --locked -p goat2-host-cua --lib` | 834 passed, 6 ignored |
| `cargo test --locked -p goat2-host-mcp-dispatch --lib`, the tests of this change | still running at this commit |
| `node scripts/check-ratchets.ts`, on `feat/goat-apps-core-merged` after the split | no ceiling exceeded |
| `cargo metadata ... \| python3 scripts/check-layers.py`, `python3 scripts/check-frontend-layers.py` | 0 violations |
| `node scripts/mcp-catalog-codegen.ts --check` | in sync |
| `node scripts/check-secret-access.ts` | 60 rows match |
| `node scripts/check-discipline.ts`, trial merge with integration `9548df53f29` and `goat2` `0bcbb62fd15` | 99 of 100 test lines in `crates/`, no other finding there |
| `cargo fmt --check` | clean |
| `.dSYM` folders in `target/debug/deps` | 0 |

Red first: `an_answer_of_an_agent_closes_the_run_that_hears_it` failed before the host remembered who answered. After an
agent's answer the run still got `goat_apps.list`. The same holds for the last two fixes.
`a_question_in_a_run_does_not_hide_who_set_its_goal` failed because the owner's question hid who had set the goal, and
`a_bridge_wakes_the_owners_bot_which_answers_through_it` failed because the agent in a fork of an outside thread got the
list.

Reviews by somebody who did not write the code, reading only:

- Behaviour, wire and concurrency at `2b2a22c7d1e`: PASS.
- Security, six rounds from `082af068dd4` to `6bdfbc47210`: PASS in the last one. A second reviewer then found the answer in
  the middle of a run.
- Security of that fix at `73d2e661b1e`: PASS. Its one P2, a question that the engine takes back, is fixed in the commit
  after it.
- Security at `684ec8f4c3f`, by two reviewers: one PASS. The other found the goal and the message from a thread that
  another machine or a fork of an outside thread runs. Both are fixed in the commit that adds this line. Nobody but the
  author has read that fix.

NOT RUN:

- clippy, and the full suites of the touched crates other than `goat2-host-cua`, on the final commit.
- Linux and Windows.
- A real window, a real engine and a real server elsewhere. The tests use a fake engine and a server on this computer.
- An older GOAT on the other machine, by a test.

## Before secrets and webhooks are turned on

The gate (`refuse_closed` in `apps/secrets.rs`) keeps apps from both. It opens when all of this is true.

1. **A value goes only to the site it is saved for.** True since 2027-01-01 (`vault/for_app.rs`). Before, an agent could
   bind an entry without a saved site and send its value to a server the agent named.

2. **A person confirms each binding to a program.** A program on this machine can write its value to a file, and then an
   agent can read it. No site can limit that. Open: whether this asks in full access too. The owner decides.

3. **It is settled who is asked when an app uses a secret.** Today nobody is, in any mode (`apps/remote.rs`,
   `registry.rs`). An app with a bound secret is closed to a run that somebody from outside has a part in (`user_of` in
   `goat2-host-mcp-dispatch/src/goat_apps.rs`). One way around that is left: when the owner binds the first secret of an
   app while such a run already calls it, the call was let in without that rule and gets the secret. It has to be judged
   again under the lock of the app. Proposed: no card only in full access, and only when both `secret.fetch` and the
   check for apps find the owner behind the run. Otherwise one card for each run, which names the app, the entry and the
   server. Open: whether the owner may answer "always for this app". The owner decides.

4. **A webhook proves itself before it leaves a trace.** True since 2027-01-01 (`apps/webhooks.rs`, `proven`). Before,
   anybody who claimed a signature made the host write a line into the Vault's history of uses.

5. **A webhook sets off only what the owner chose.** Its text is a stranger's. Today the run it wakes has every right of
   the bot and may use the tools of every app. Proposed: an upper limit on the mode of the bot, as for the guests of a
   channel, and only the tools of the app that sent it. Open: whether a bot in full access may be woken without the owner
   allowing it for that webhook. The owner decides.

6. **A server elsewhere reaches webhooks without the rest of GOAT's API.** True since 2027-01-01. The listener for
   webhooks takes those of apps too (`isolated_webhook_listener.rs`). Before, they were on GOAT's own port alone, so a
   tunnel to them published everything.

7. **People and agents can do it.** The window shows no controls for secrets and webhooks today (`BridgeSettings.tsx`).
   When it saves a secret for an app's server it has to save the site with it, and it has to show the address of a
   webhook. An agent that needs a new secret cannot bring it into the Vault: `handoff.create` asks the person and
   answers with a reference for one use.

8. **A real bridge ran from end to end** on macOS, Linux and Windows, and a security review covered all of the above.

## Open Gaps

1. The pull request will be over the 500-line limit, as Wave 1 was.
2. The hosted web has no route to any request of apps over Pen. It was so in Wave 1.
3. The web client does not know `goat_apps.window` yet, so an agent that opens an app asks a window that does not
   answer. An app that declares `ui.sidebar` is written into the client's own frame page. That page's policy and lockdown
   come first, so there the allowlist, WebAssembly and `fetch` of bundle files do not work.
4. The listener for webhooks opens only with the variable `GOAT2_WEBHOOK_LISTEN_ADDR`. No setting in the window does it.
   The Pen relay serves `/v1/hooks` only, so it has no public address for the webhooks of apps.
5. MCP servers that speak only revision 2026-07-28, which has no `initialize`, are refused.
6. A server can hand a secret it was given back in pieces. Scrubbing covers whole values only.
7. The bot or thread a webhook wakes reads a stranger's words with the rights it has. The frame around them and the card
   for managing apps do not stop an agent in full access from following them with its other tools. The owner should
   choose a bot with few rights for a bridge that strangers can write to.
8. A crash between the wake and the new entry in the store lets the same delivery wake once more, because a thread does
   not look for the key of a wake. For the same reason a wake has no time limit: one that ends late and comes again
   would count twice. While a thread takes long to accept one, the other requests with that key wait.
9. A page that is on screen keeps the network policy it came with after `set_bridge` until its window loads it again. It
   loses storage and tools at once.
10. Closed. `resolve_for_app` writes each use into the Vault's history (`vault/audit.rs`) before it gives out a value.
11. The window takes public https addresses only (`BridgeSettings.tsx`). It shows an app that an agent connected to a
    server on this computer as blocked, although it works.
12. Other tools that manage this machine use `authorize_local_owner` alone. It looks neither at who started a thread nor
    at who is behind a run. It is so in `goat2` and not changed here.
13. For JUN to decide, it is so in `goat2` at `24877dd4b5f` and not changed here. The prompt of a side chat that an agent
    opens is logged as if the person had written it (`goal_side_compact.rs:150-156`, `part2_ops.rs:52-60`, `send.rs:372`). In full access its run
    then passes every check that asks whether a person started it, also when an outsider's message is behind the agent.

Follow-ups of low priority, from the reviews:

- Some runs of the owner cannot use apps until the log says more. A message the owner writes always opens one that can.
  - A run that hears an answer or an edit from before the last restart, or an answer that the owner's own agent gave. An
    optional field in `request.resolved` and `input.changed` that says who it was would settle all of them.
  - A run that a scheduled task starts. The task would have to keep who made or changed it.
  - A run that starts from the report of a thread on another machine.
  - A run that hears from a thread which another machine started.
  - A run with a follow-up of the host, once an outsider, a schedule or a notice has reached the thread, or a child that
    reported there is deleted. After a restart also with more than 32 messages of other agents in the thread.
- `background-wait:` counts as the thread's own work (`OWN_WAKES`). It can bring the reply of another thread, and with it the
  words of somebody outside, into a run that then has apps. Taking it out would also refuse the normal case, in which the
  owner's agent waits for its own child and then changes an app. The check has to ask who stands behind the awaited thread.
- An edit of a queued message counts as the owner's unless its caller says otherwise (`as_outside_edit`). A new way to edit
  has to say so.
- Approvals take places among the 4,096 things that the host remembers as the owner's, although nobody asks for them.
- Three gaps that only a run already under way can use: the engine knows an agent's answer shortly before the log does, a side
  chat carries the text of its parent, and the mark of a launch from outside is written in a second step.
- The comments of `OriginClient` and `ThreadCard.origin_client` in the contracts still say "display only". They are in ten
  generated schemas, so they wait for the next change of that contract.
- A program that crashes between its handshake and a call is not tried again. The caller is told so.
- A program whose call ran out of time goes on until its idle time ends it. Stopping it also has to take it off the list
  of running programs, or every later call would fail.
- Calls by the name `goat_apps.<action>` are not offered in code cells (`code_run/port.rs`). `goat_apps.manage` is.
- The unpacked folder of a program stays on disk over a restart until the app starts or goes.
- The store cleans up unused files at its start and holds the start up meanwhile.
- The kept session of an app's server stays in memory after the app is gone.
- An uninstall deletes the stored data before the registry change commits, so that no app installed later finds it. Should
  the commit fail, the person gets an error, the app is still listed without its data, and removing it again works.
- A message from another machine counts as the owner's only when that machine vouches for it, which it does for runs in
  full access. A message a person approved after its run ended counts as from outside.
- A fork whose original was deleted no longer says who started it, so its agent has no apps.
- A misspelled `secretSlot` in `remoteMcp` is ignored. With two bearer slots the server then gets no secret.
- A server that reports a forgotten session with a JSON-RPC error in a 200 stays stuck until its address or secret
  changes, or GOAT restarts.
- An entry the owner tightens after it was bound is no longer read, so it is no longer taken out of webhook bodies either.
