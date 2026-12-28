# Public webhook ingress: offline buffer, address rotation and Hub failover

Follows [Stage 2](./2026-12-22-public-webhook-ingress-stage2.md) (#6402, #7046). Class C4: public ingress, secrets, wire.

## Goal

- A sender gets a success while the Hub is offline, and its webhook runs once, in order, when the Hub is back within 72
  hours.
- A leaked address can be stopped or replaced at once, and nothing sent to it arrives later.
- The owner can be told why a public address works, waits or does not.
- Portable public webhooks move with the Hub.

Not in scope: a live deployment, the compiled relay lists, screens, the contracts, gateway and scheduler crates.

## Baseline & Audit Evidence

Baseline `072c9ac5de` (`origin/goat2`, 2026-12-28). Observed in source at that commit:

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
| W2 | With it on, a Hub asks for 24 hours for each route. The owner can set 0 to 72 hours per webhook, kept in `auto_hub/offline-ttl.json` | The gateway's route record has no field for it, and that crate belongs to another lane |
| W3 | AES-256-GCM from `ring`, which the relay already uses. Each record has its own key, derived with HKDF from the key file and a random salt. The readable header (id, token hash, account, times) is authenticated with the payload | No new dependency. A record can not be moved to another route or given more time |
| W4 | One file per delivery, written, synced and renamed, then its folder synced, before the sender gets a success | A success is a promise |
| W5 | Quotas hang on the hash of a registered token, checked after the `404` for unknown ones: 200 items and 16 MiB per route, a quarter of the relay's total per account, 10,000 items and 512 MiB in all | Unknown tokens reach no quota, and one account with many routes can not fill the relay |
| W6 | A full route is `429`, a full relay `503`, both with `Retry-After`. A kept delivery is `200`, or `202` with `--webhook-offline-status 202` | Some senders take only `200` for a success |
| W7 | While earlier deliveries wait, a new one for the same route waits behind them, also when the Hub is back | Otherwise it overtakes them |
| W8 | Only `Stored`, `Duplicate` and a `400`, `401`, `404`, `409` or `413` end a kept delivery. A `429`, a `503` and a stale epoch are retried after 1 to 60 seconds | Those are not about the delivery. Dropping it on a rate limit would lose it |
| W9 | At most four routes drain at a time, 32 deliveries per turn, one unanswered per route, 50 ms apart | A long backlog neither floods a Hub nor holds up the others |
| W10 | The Hub checks timestamped signatures against the time the relay received the request, refuses times older than 72 hours, applies the endpoint's rate limit and remembers the relay's id for 73 hours | See the audit above |
| W11 | A revocation or rotation deletes what was kept for the old token before it is confirmed. A start deletes records whose token has no route | A crash in between leaves nothing behind |
| W12 | A rotation may name a grace of up to 24 hours. What the old token accepted in that time still arrives | A planned change should not lose anything. The default is an immediate stop |
| W13 | The version travels in the id of `Ready`, which older relays only echo, and the host names it with a message to link 0, which older daemons drop | No older peer sees a shape it refuses |
| W14 | A Hub that did not name the version gets no kept deliveries. They wait | Without the id it could run one twice |
| W15 | An uplink that is connected but whose account may not host webhooks is `503`, and nothing is kept for it | A plan that ended should not go on using storage |
| W16 | After a Hub move is installed, the old Hub hands over each portable webhook. It asks which chats arrived before it holds anything, and the relay's binding decides who has it | A computer from before this answers with an error, and nothing changed |
| W17 | A webhook that did not get through in two minutes, or that the new Hub refuses, goes back to the old one and rests for 30 minutes | Its senders get `503` while it is on its way |

### What encryption covers

It covers copies of the buffer without the key file: a disk image, a snapshot, a backup of the folder. It does not cover
someone who controls the running relay, which sees requests in the clear anyway. Put the key file on another volume with
`--webhook-offline-key` to make the first case real.

W10 lets a relay that turned hostile present a timestamped request up to 72 hours after it was signed. It still can not
forge one, and the Hub refuses a request it already ran while it remembers that request's signature. An owner who does not
want this sets the webhook's offline time to 0, but the Hub does not yet refuse late deliveries for such a route by itself.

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

**Watch.** The number and size of files in `routes.json.offline`, and the log lines "expired before their Hub came back" and
"could not be kept".

**Turn off.** Set `--webhook-offline-ttl-secs 0` and restart. What is kept already is still delivered or expires.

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
| Older hosts, daemons and relays | `messages_without_the_new_fields_look_as_before`, `deliveries_kept_without_a_host_reach_one_that_says_it_knows_them` |
| Offers and reasons | `the_owner_can_tell_why_an_address_works_or_not` |
| Webhooks follow the Hub, others stay | `portable_webhooks_follow_the_hub_and_the_others_stay_home` |

The folder sync test failed before its fix. Ten safeguards were then broken one at a time (encryption, authenticated header,
expiry, deletion only after an answer, retryable answers, deletion on revocation, order, the race with a revocation, arrival
time, remembered ids), and a test failed for each.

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
