# Public webhook ingress: offline buffer, address rotation and Hub failover

Follows [Stage 2](./2026-12-22-public-webhook-ingress-stage2.md) (#6402, #7046). Class C4: public ingress, secrets, wire.

## Goal

- A sender gets a success while the Hub is offline, and its webhook runs once, in order, when the Hub is back within 72
  hours.
- A leaked address can be stopped or replaced at once, and nothing sent to it arrives later.
- The owner can be told why a public address works, waits or does not.
- Portable public webhooks move with the Hub.

Not in scope: a live deployment, the compiled relay lists, screens, the contracts and scheduler crates. The gateway crate
got one more way in for late deliveries (W10, W18), agreed with the coordinator after its own lane had merged.

## Baseline & Audit Evidence

Audited at `072c9ac5de` and rebased onto `1df5b88fb5` (`origin/goat2`, 2026-12-28), which brought #7646 and #7647.
Observed in source:

- `goat2-pen-relay/src/webhook_ingress/registry.rs:413-434` renamed the state file and never synced its folder.
- `edge.rs` answered `503` for an offline Hub, so a sender without retries lost the webhook.
- Every wire shape in `goat2-pen-proto/src/webhook.rs` refuses unknown fields, and a refused frame ends the uplink. A new
  field sent to an older peer would cut its connection.
- `goat2-host-gateway/src/gateway/webhooks/verify.rs` checks Slack, Standard and Standard Webhooks timestamps against the
  clock of now. A delivery handed over hours late is a `400`, although its sender already has a success.
- The same file keeps the id of a delivery with only a bearer or URL secret for 24 hours, less than a relay may wait.
- `webhook_transfer` had no caller outside its tests, and `archive/routines.rs` left every webhook behind.

## Decisions

| Id | Decision | Reason |
|---|---|---|
| W1 | Off unless the operator sets `--webhook-offline-ttl-secs`. The effective time is the shorter of the relay's and the route's | An upgrade changes nothing by itself |
| W2 | With it on, a Hub asks for 24 hours for each route. The owner can set 0 to 72 hours per webhook, kept in `auto_hub/offline-ttl.json` | The gateway's route record has no field for it |
| W3 | AES-256-GCM from `ring`, which the relay already uses. Each record has its own key, derived with HKDF from the key file and a random salt. The readable header (id, token hash, account, times) is authenticated with the payload | No new dependency. A record can not be moved to another route or given more time |
| W4 | One file per delivery, written, synced and renamed, then its folder synced, before the sender gets a success | A success is a promise |
| W5 | Quotas hang on the hash of a registered token, checked after the `404` for unknown ones: 200 items and 16 MiB per route, a quarter of the relay's total per account, 10,000 items and 512 MiB in all | Unknown tokens reach no quota, and one account with many routes can not fill the relay |
| W6 | A full route is `429`, a full relay `503`, both with `Retry-After`. A kept delivery is `200`, or `202` with `--webhook-offline-status 202` | Some senders take only `200` for a success |
| W7 | While earlier deliveries wait, a new one for the same route waits behind them, also when the Hub is back. This is decided once the request's body is there, in one step per address with its time of arrival and its place in line, and records are written in that order. When keeping was turned off meanwhile, the new one gets `503` (`offline_backlog`) until they are through. A Hub too old to take kept deliveries still gets new ones | Otherwise it overtakes them. An old Hub would block the address for up to 72 hours |
| W8 | Only `Stored`, `Duplicate` and a `400`, `401`, `404`, `409` or `413` end a kept delivery. A `429`, a `503` and a stale epoch are retried after 1 to 60 seconds | Those are not about the delivery. Dropping it on a rate limit would lose it |
| W9 | At most four routes drain at a time, 32 deliveries per turn, one unanswered per route, 50 ms apart | A long backlog neither floods a Hub nor holds up the others |
| W10 | The gateway checks the signed time of a kept delivery against the time the relay received it, 72 hours ago at most. Secrets, hold and rate limit go by the time now. It is stored under its time of arrival, so a routine's `maxDeliveryAgeMinutes` counts the wait | See the audit above. A secret whose grace is over proves nothing, also for a request that was signed before |
| W11 | A revocation or rotation deletes what was kept for the old token before it is confirmed. A start deletes records whose token has no route | A crash in between leaves nothing behind |
| W12 | A rotation may name a grace of up to 24 hours. What the old token accepted in that time still arrives | A planned change should not lose anything. The default is an immediate stop |
| W13 | The version travels in the id of `Ready`, which older relays only echo, and the host names it with a message to link 0, which older daemons drop | No older peer sees a shape it refuses |
| W14 | A Hub that did not name the version gets no kept deliveries. They wait | Without the id it could run one twice |
| W15 | An uplink that is connected but whose account may not host webhooks is `503`, and nothing is kept for it | A plan that ended should not go on using storage |
| W16 | After a Hub move is installed, the old Hub hands over each portable webhook. It asks which chats arrived before it holds anything, and the relay's binding decides who has it | A computer from before this answers with an error, and nothing changed |
| W17 | A webhook that did not get through in two minutes, or that the new Hub refuses, goes back to the old one and rests for 30 minutes | Its senders get `503` while it is on its way |

| W18 | The signed content (whatever secret signed it) and the sender's id of every proven delivery are remembered in the transaction that stores it (`webhook_relay_seen`), also of one that came straight to the Hub, and the relay's id of a kept one. They travel with a webhook that moves | A crash between two commits ran a delivery twice. A request may reach the Hub's own address first and a relay later. Replay keys of timestamped schemes end minutes after the signature, too early to stop a late repeat |
| W18a | A row stays 74 hours past the last moment a repeat may still arrive: 74 hours for content with a signed time and for a relay's id, 146 hours for GitHub, body HMAC, Vercel and Stripe event ids, 98 hours for other sender ids | A sender may repeat an untimed request after up to 72 hours, and that repeat may then wait 72 hours at the relay |
| W18b | A live request is also checked against the content rows, for as long as its replay window lasts | Replay keys depend on the secret, so a request signed again after a rotation passed them |
| W18c | The first start with this memory copies the replay keys an endpoint has into it | What ran before the update is known by nothing else, and a repeat of it may arrive until such a key ends and then wait |
| W18d | A kept delivery whose name has a row from more than its window later is not a duplicate. It is set aside (W19a) | A sender may use a name again for another event, for example a daily key sent straight to the Hub while yesterday's waits |
| W19 | These rows are apart from the 8,192 replay keys an endpoint may hold, 50,000 per webhook at most. The relays' ids go last, there and in a move. What goes for space leaves its latest arrival behind, for signed content, sender ids and relay ids each, under every scheme | With the replay keys they would turn busy webhooks into `429` |
| W19a | A kept delivery that such a dropped row could have stopped gets `503` with the reason `may_have_run`, and nothing is stored. It is never called a duplicate, which would delete it. The owner sees it among the refused requests. See "When the Hub can not tell" | It may have run, and it may be one that never did |
| W20 | A record that does not open any more is renamed to `.damaged`, one that may have run to `.may-have-run`. Neither is sent, and the ones behind it go on. They count against the limits of W5, and are deleted with their address or at their time | Their senders have a success. The answer would not change, so trying again would block the address for up to 72 hours. Without the limits they could fill the disk |
| W21 | A revocation or rotation tells its caller whether the relay confirmed it. If not, the Hub asks again after 2 to 60 seconds and after a restart. A new address stays on the relay of the old one when that is connected. Otherwise the old relay is still told (`webhook_public_routes_left`), and the change counts as confirmed when both answered | Until then the relay still takes requests for the old address, although this Hub runs none of them |
| W22 | A Hub holds 64 deliveries in memory at most, over all its connections, and answers `503` for the ones past that | A store that hangs must not fill the memory |
| W23 | Deliveries of the same millisecond run in the order they were stored | Their ids are hashes and say nothing about order |

### What encryption covers

It covers copies of the buffer without the key file: a disk image, a snapshot, a backup of the folder. It does not cover
someone who controls the running relay, which sees requests in the clear anyway. Put the key file on another volume with
`--webhook-offline-key` to make the first case real.

W10 lets a relay that turned hostile hold back a timestamped request and present it up to 72 hours after it was signed. It
can not forge one, and it can not have one run twice, whether the first time was live or late (W18). A webhook with only a
URL token or bearer secret has no such protection: that secret passes through the relay. An owner who does not
want this sets the webhook's offline time to 0, but the Hub does not yet refuse late deliveries for such a route by itself.

### When the Hub can not tell

The two promises are that nothing runs twice and that nothing with a success is lost silently. With bounded memory there
is a case where one delivery can not have both: its row, if there was one, was dropped. The choice is:

- **Run it:** may run a payment or a deploy twice. Not done.
- **Call it a duplicate:** the relay deletes it, and nobody learns that it never ran. This was the behaviour before.
- **Retry until it expires:** the answer never changes, everything behind it waits, and it is lost in the end.
- **Set it aside (chosen):** it does not run, the others go on, and it is visible in the webhook's refused requests with
  its delivery id and in the relay's log and folder. The owner has the sender send it again when it is missing. A live request
  is not subject to this check, only to its replay window.

So a double run is excluded at the price of a late delivery that needs a person. An exact match is always a duplicate,
and a delivery from after everything that was dropped always runs. The limit is far off in normal use: a GitHub webhook
can not accept more than about 4,100 deliveries in 72 hours (its replay keys are full then), which is about 25,000 rows.
A Slack webhook reaches it at about 11 deliveries a minute for three days, and then only a delivery that is older than those
50,000 rows is affected. A move is the likelier cause, see gap 11.

## Deployment on the existing relay server

NOT RUN: nothing here was tried on a live server. Values in angle brackets are the operator's.

**Port.** Senders have to reach the listener on port 443, because a `Host` with any other port is refused. The relay itself
uses 443 already, so pick one:

1. A second address on the same machine: `--listen <address-1>:443` and `--webhook-listen <address-2>:443` with
   `--webhook-cert` and `--webhook-key`. The listener then sees each sender's address and limits connections by it. Check
   in the provider's console that the second public address is free of charge before using it.
2. A TLS proxy on the same machine that serves the webhook name and passes requests to `--webhook-listen 127.0.0.1:8090`
   without a certificate. Set `--trust-proxy-cidrs 127.0.0.0/8` and let the proxy set `X-Forwarded-For`. Every other
   route of the relay trusts that header from the same range too.

**Before.**

- The Rust relay is needed. The Go relay has none of these flags.
- An `A` record for `<hooks.example.com>`, and port 443 open for that address in the provider's network rules and the
  machine's own firewall.
- A certificate for that name. `--autocert` covers only the relay's own name. The files are read again when they change.
- At least 1 GiB free where the state file lives. The folder belongs to the relay's user, mode `0700`.
- Copy the state file. See "Back out".

**Flags to add to the running command.**

```text
--webhook-listen <address-2>:443
--webhook-host <hooks.example.com>
--webhook-state /var/lib/goat2-pen/webhooks/routes.json
--webhook-cert /etc/goat2-pen/hooks.crt
--webhook-key /etc/goat2-pen/hooks.key
--entitlement-keys-file /etc/goat2-pen/entitlement-keys.json
--webhook-offline-ttl-secs 86400
--webhook-offline-route-items 200
--webhook-offline-route-mib 16
--webhook-offline-items 10000
--webhook-offline-mib 512
--webhook-offline-key /etc/goat2-pen/webhooks-offline.key
```

One or more `--entitlement-key kid=<key>` work in place of the file. With either, the relay also needs exactly one of
`--require-entitlement` and `--allow-anonymous-uplink`. `--webhook-offline-ttl-secs 259200` is the 72 hour maximum. The key
file is made on the first start when its folder is writable, and otherwise has to hold 32 random bytes with mode `0600` or
`0400`.

**Check.**

1. `curl https://<hooks.example.com>/healthz` answers `{"service":"goat2-webhook-ingress","ready":true}`.
2. A `POST` to `/v1/hooks/` and an unknown token answers `404`, and `routes.json.offline` stays empty.
3. Give a test webhook a public address, stop its host, send one request. The answer is a `200` with `"buffered":true` and
   one `.hook` file appears. Start the host: the file goes and the routine runs once.

**Watch.** The number and size of files in `routes.json.offline`, and the log lines "expired before their Hub came back",
"could not be kept", "is damaged and was set aside" and "may have run already".

**Damaged records.** A `.damaged` file did not open and was not delivered. With a good copy from a backup, stop the relay, put
the copy back under the name without `.damaged`, delete the damaged one and start again. Its time limit still counts.

**Records that may have run.** A `.may-have-run` file was not delivered, because the Hub does not know any more whether it
ran. Putting it back under its old name gets the same answer. Its owner finds it in the webhook's refused requests and has
its sender send it again. It is deleted at its time.

**Turn off.** Set `--webhook-offline-ttl-secs 0` and restart. What is kept already is still delivered or expires. New requests
to an address whose Hub is back get `503` until its kept ones are through.

**Back out to an older relay.** It refuses a state file with the new fields, so remove them while the relay is stopped:

```sh
jq -c 'del(.routes[].offlineTtlSecs, .routes[].previous)' routes.json > routes.json.old && mv routes.json.old routes.json
```

It does not read `routes.json.offline`. Drain first, because what is left there is not delivered.

**Lost key.** The relay does not start while records exist that its key can not open. To give them up, delete
`routes.json.offline` and start it again.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/pen-relay-webhook-offline-buffer-rotation-and-failover` | lane WEBHOOK-W4 | this entry | delivered as a bundle, see the pull request |

## Verification Proofs

The commands and results on the final commit are in the pull request body. What the new tests show:

| Behaviour | Test |
|---|---|
| No readable body, header, URL secret or token on disk, modes `0600` and `0700` | `a_kept_delivery_is_sealed_on_disk_and_arrives_after_a_restart` |
| Deleted at its time, 72 hours at the latest | `a_delivery_is_deleted_at_its_time_and_72_hours_at_the_latest` |
| Unknown tokens use no quota | `requests_with_unknown_tokens_never_use_a_quota` |
| A cut in the middle loses, repeats and reorders nothing | `a_drain_cut_off_in_the_middle_goes_on_in_order_without_a_loss_or_a_repeat`, and over real sockets `deliveries_kept_for_an_offline_hub_arrive_in_order_after_it_reconnects` |
| Revoked and rotated addresses | `a_revoked_address_is_404_at_once_and_nothing_sent_to_it_arrives`, `rotation_replaces_the_token_in_one_step` |
| Stored once after days, under every signature scheme | `a_delivery_kept_for_days_is_stored_once_under_every_scheme` |
| Stored and remembered together, or neither | `a_delivery_and_its_relay_id_are_stored_together_or_not_at_all` |
| Live, then late, and late, then again under another id | `a_signed_request_that_ran_live_does_not_run_again_as_a_kept_one`, `a_signed_request_that_ran_late_does_not_run_again` |
| No `429` from what is remembered, and a limit for it | `what_relays_delivered_never_blocks_an_endpoint_and_stays_bounded` |
| Straight to the Hub, then late, and the other way round after a new secret | `a_request_the_hub_took_itself_does_not_run_again_as_a_kept_one`, `a_kept_request_that_ran_does_not_run_again_at_the_hubs_own_address` |
| A repeat after three days that waits three more | `a_late_retry_that_then_waited_for_days_is_the_same_event` |
| A name used again while the first event waits, and what ran before the update | `a_name_that_was_used_again_does_not_end_the_event_that_waits`, `what_ran_before_the_update_does_not_run_again`, `what_ran_before_the_update_does_not_end_an_older_event_that_waits` |
| Same body again after its window, without a signed time | `a_body_that_comes_again_after_its_window_is_a_new_delivery` |
| What was dropped, for signatures without a time and for event ids | `a_forgotten_request_without_a_signed_time_does_not_run_again`, `a_forgotten_event_id_does_not_let_the_event_run_again` |
| No duplicate for one that never ran | `a_delivery_that_never_ran_is_not_called_a_duplicate_after_a_move`, `a_relay_id_outlives_everything_else_and_is_never_dropped_silently` |
| Set aside, others go on, counted, deleted in time | `a_delivery_that_may_have_run_is_set_aside_and_the_others_go_on`, `what_was_set_aside_goes_with_a_revoked_address_and_not_with_a_grace`, `the_relay_is_told_when_a_kept_delivery_may_have_run` |
| Remembered across a move | `a_webhook_that_moves_takes_along_what_relays_delivered`, `a_relay_id_moves_first_when_not_everything_fits` |
| Relay ids past the limit | `a_relay_id_outlives_everything_else_and_is_never_dropped_silently` |
| The same request under a new secret | `a_request_signed_again_after_a_new_secret_is_the_same_request` |
| A new address on another relay | `a_relay_that_loses_an_address_to_another_is_told_too` |
| Order inside a millisecond, and behind a write under way | `deliveries_of_the_same_millisecond_run_in_the_order_they_came`, `a_request_does_not_overtake_one_that_was_about_to_be_kept`, `requests_are_written_in_the_order_they_were_taken`, `a_sender_that_hangs_up_leaves_the_order_as_it_is` |
| Order when keeping is turned off, and for slow requests | `a_backlog_keeps_its_place_when_keeping_is_turned_off`, `a_slow_request_does_not_overtake_what_was_kept_meanwhile` |
| Damaged records | `damaged_records_are_deleted_with_their_address_and_at_their_time` |
| A revocation the relay could not save | `a_revocation_the_relay_could_not_save_is_asked_for_again` |
| Memory while the store hangs | `deliveries_past_the_queue_are_refused_at_once` |
| Older hosts, daemons and relays | `messages_without_the_new_fields_look_as_before`, `deliveries_kept_without_a_host_reach_one_that_says_it_knows_them` |
| Offers and reasons | `the_owner_can_tell_why_an_address_works_or_not` |
| Webhooks follow the Hub, others stay | `portable_webhooks_follow_the_hub_and_the_others_stay_home` |

The folder sync test failed before its fix. Ten safeguards were then broken one at a time (encryption, authenticated header,
expiry, deletion only after an answer, retryable answers, deletion on revocation, order, the race with a revocation, arrival
time, remembered ids), and a test failed for each.

Third review round (4 P1): each new test above for W7, W18 to W20 was run on `23c5350457` first. All failed there except
`a_body_that_comes_again_after_its_window_is_a_new_delivery` and `a_sender_that_hangs_up_leaves_the_order_as_it_is`, which
guard the new code, and `the_relay_is_told_when_a_kept_delivery_may_have_run`, which needs its new columns.

NOT RUN: a live deployment, a public listener on the internet, macOS, Windows, a mesh of real machines, a relay from before
this change against a new host (the shapes are compared, the old binaries were not run).

## Open Gaps

1. No screen or command reaches `webhook_transfer::relay_control` yet, which has the relay offers, a route's state, the
   offline time, revocation and rotation. The gateway, contracts and web lanes have to call it.
2. A Hub that is gone for good can not hand its webhooks over: a move needs its signature. The relay keeps deliveries until
   it returns or they expire.
3. A webhook with more than about 2 MiB of waiting deliveries does not move, since a bundle travels in one message. It stays
   on the old computer, and the log says why.
4. When a plan ends while the Hub is offline, the relay can not know, and keeps deliveries for that route until they expire.
5. `pen/protocol/CONTRACT.md` does not describe the new messages yet. It was outside this lane.
6. Webhooks from Stripe, Linear, Vercel and GitLab's secret token stay on the old computer when the Hub moves. The gateway
   does not export endpoints with sender rules yet (#7647).
7. The grace of a planned rotation is kept in memory. A Hub that restarts before the relay confirmed stops the old address
   at once instead.
8. During the grace of a planned rotation the old and the new address have a queue each. Order holds within an address and
   not between the two.
9. When a kept file can not be deleted, for example on a read-only disk, a revocation is confirmed anyway. The record is out
   of the queue and never delivered, and the deletion is tried again every minute and at the next start.
10. The listener's limit on open requests, in all and per sender address, comes before the look at the token. Past it even an
    unknown address gets `503` and not `404`.
11. A move takes 8,192 keys at most, replay keys included. A GitHub webhook uses four per delivery, so with more than about
    2,000 deliveries in the days before a move, kept deliveries of the next 72 hours are set aside (W19a). Slack and other
    signatures with a time are affected only for what arrived up to minutes after the latest dropped delivery.
12. Without a signature and without a sender id, two copies of a request look like two requests, on every way into the Hub.
    This is so for a URL token, a bearer secret and GitLab's secret token. A sender that sends one of those to the relay
    and to the Hub's own address runs it twice. An `Idempotency-Key` prevents that.
13. A request signed with a secret whose grace is over when the Hub returns is refused with `401` and deleted at the relay
    (W10). The owner sees it among the refused requests.
14. Replay keys carried over by the update (W18c) hold the signature of the secret of that time. If the owner also changes the
    secret within three days after it, a late repeat of an untimed request without a sender id can run again. Closing this
    would set aside every kept delivery of those webhooks for three days after the update.
15. They are carried over once. What an older version runs after a rollback has only replay keys, and a late repeat of it can
    run again once the Hub is updated again. Two hosts at once on one data folder are refused by the thread store's lock.
