//! `HostFrame` variants, part 2 of 3: projects, providers, inbox, attention, settings, card/thread streams,
//! mesh/phone hello, browser tab owners, agent cursor, streaming items/text and pages. First the phone push seal key.
//! Each part appends its variants and passes them on; the last part calls `host_frame_enum!` in `subscribe.rs`.

macro_rules! host_frame_cards_threads {
    ($($variants:tt)*) => {
        host_frame_vcs_runtime! {
            $($variants)*
            /// An alert the host let through for the phone (capability `phone_alerts/1`): the same decision as
            /// its push doorbell (output gate, bot alerts, finished-turn mode, quiet hours, desktop hold and
            /// presence), sent the moment it is admitted, so a `notification_dismissed` for it always comes
            /// after. Host-wide and unsolicited, sent only to paired phone connections that sent
            /// `set_client_presence` and may read orchestration; older clients drop the unknown frame type.
            /// `viaPush` is true when the host also sends it to its push relay under the same `eventId`, so a
            /// phone registered there can leave it to the push.
            /// `title` (a thread or bot name) and `subtitle` (a side chat or routine name) are at most 120 bytes.
            /// `preview` is the summary of the reply or answer, the reason a run ended or the exact text of a request,
            /// at most 240 bytes. An alert without `title` and `preview` hides its text (`hidePreviews`). `detail` is
            /// the kind of request or cause, for the phone to word. `bodyCut` says that `preview` is not the whole
            /// request, so nothing on the phone may approve it. All of it travels only on this end-to-end encrypted
            /// socket and in sealed pushes: the push relay never reads message text.
            PhoneAlert {
                event_id: String,
                kind: crate::PhoneAlertKind,
                thread_id: crate::ThreadId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                bot_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                request_id: Option<crate::RequestId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                subtitle: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                preview: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                detail: Option<crate::PhoneAlertDetail>,
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                body_cut: bool,
                via_push: bool,
            },
            /// The answer to a paired phone's push_seal_key, on its own end-to-end encrypted socket only. confirmed
            /// is true once the host seals with this key; pushSealKey (32 bytes, base64url) is there only while the
            /// phone still has to confirm it. After a disable keyEpoch is 0 and kid is empty.
            PushSealKey {
                req_id: String,
                environment_id: String,
                account_id: String,
                device_id: String,
                key_epoch: u32,
                kid: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                push_seal_key: Option<crate::PushSealKeyMaterial>,
                confirmed: bool,
            },
            /// Whole list of live projects in the host's stored order; no host field.
            Projects {
                sub_id: String,
                projects: Vec<crate::Project>,
            },
            /// Every thread group this host keeps, for `subscribe_thread_groups`: sent on subscribe and after each
            /// change to a group (never on member progress; a member's status is on its card).
            /// Large snapshots are paginated in bounded chunks: `cursor` is absent on page 0 (replace client state)
            /// and present on continuation pages (append/dedup) until `has_more` is false.
            ThreadGroups {
                sub_id: String,
                groups: Vec<crate::ThreadGroup>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                cursor: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                next_cursor: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                has_more: Option<bool>,
            },
            /// This host's external jobs, for `subscribe_external_jobs`: sent on subscribe and after a job's counts,
            /// title or state change (a burst sends one frame). Every frame replaces the one before it and holds no
            /// child card.
            ExternalJobs {
                sub_id: String,
                /// Jobs with a running or waiting thread, latest launch first, at most
                /// [crate::EXTERNAL_JOBS_ACTIVE_MAX].
                active: Vec<crate::ExternalJob>,
                /// Every active job, also those `active` has no room for.
                active_total: u32,
                /// Jobs with nothing running or waiting and not archived (`external_job_list` with `past`).
                past_total: u32,
                /// Archived jobs with nothing running or waiting (`external_job_list` with `archived`).
                archived_total: u32,
                /// Jobs that changed since this subscription's last frame, or were removed: ask again for an open
                /// `external_job_detail` or a loaded page that shows one. Empty on a subscription's first frame, which
                /// says nothing about what changed before it: ask again for everything open then.
                changed_job_ids: Vec<crate::ExternalJobId>,
            },
            Providers {
                sub_id: String,
                /// Present when this feed serves another Pen-linked machine; absent for the local host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                providers: Vec<ServerProviderEntry>,
                /// True when this host can move a started thread to another provider instance (G16,
                /// `provider.switched`). A UI offers the switch only when this is true AND both
                /// instances report `supportsProviderSwitchingViaHandoff`, never on the engine flag
                /// alone. Present only as `true`; absent on hosts before E2's handoff delivery (H2).
                #[serde(
                    default,
                    skip_serializing_if = "crate::serde_util::is_false",
                    deserialize_with = "crate::serde_util::true_when_present"
                )]
                #[ts(type = "true", optional)]
                #[schemars(schema_with = "crate::serde_util::true_schema")]
                provider_handoff: bool,
            },
            /// Every open inbox item (answer for `subscribe_inbox`). Without `part` the frame is the whole
            /// list, as before. With `part` (C5-20; sent only to a subscription that set `acceptParts`)
            /// the list is split over several frames: the host sends one snapshot's parts back to back,
            /// all with the same `snapshotId`, `index` 0, 1, 2, ... and `last: true` on the final one.
            /// Back to back means no other `inbox` frame of that subscription comes between them (frames
            /// of other subscriptions, cards or threads, may), and a host never abandons a snapshot
            /// partway: it finishes it, then sends the next. Each part's `items` serialize to at most
            /// [crate::limits::INBOX_PART_MAX_BYTES] bytes of JSON, with one exception: the host never cuts
            /// an item, and an item whose JSON alone is larger travels alone in its own part (the only
            /// kind of part over the bound; an item's context is bounded, but its title, options and
            /// questions are not). A part is empty only when the whole list is. The client collects the
            /// parts of one `snapshotId` and replaces its whole list only when the `last` part arrives;
            /// until then it keeps showing the previous list. Anything else on that subscription before
            /// the `last` part (another `snapshotId`, an `inbox` frame without `part`, an `index` that
            /// is not the next one, or a first part with `index` above 0) is a host error. An unfinished
            /// snapshot belongs to its subscription: the client drops it on such an error, on
            /// `unsubscribe`, on an `error` frame for that `subId` and when the connection drops. After a
            /// host error it unsubscribes and subscribes again; subscribing again always uses a new `subId`
            /// (a host writes no frame of a subscription once it is unsubscribed or replaced; a client still
            /// ignores any frame under the old `subId`, which an older host may send, C5-33). A host that
            /// cannot send a part (for example its send queue for that subscription
            /// is full) ends the subscription with an `error` frame for that `subId`; it never skips a part.
            /// A host may send a list that fits in one frame (its own outgoing message limit) whole or as
            /// one part (`index` 0, `last: true`), and never sends a truncated list.
            Inbox {
                sub_id: String,
                items: Vec<crate::decision::DecisionItem>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "InboxPart")]
                part: Option<InboxPart>,
                /// Threads whose items this list leaves out because they could not be read (C5-31). Carried
                /// by a whole list or by the `last` part of a split snapshot; on a whole list or a completed
                /// snapshot, absence means the host reported no unreadable thread. A non-last part carrying it
                /// is a host error (C5-20's procedure: drop the snapshot, subscribe again with a new `subId`).
                /// The client shows that `total` threads couldn't be read. goat2-host fills it from goat2
                /// ca59cd03b0 on (lane E), so absence means every thread was read; an older host never sends
                /// it and may leave out a damaged thread silently. Absent-only; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "InboxUnreadable")]
                unreadable: Option<InboxUnreadable>,
            },
            /// New bot attention events in `sequence` order (answer for `subscribe_attention`). With
            /// `gap` (C5-22, lane E): no event numbered `gap.from` to `gap.to` (inclusive) will arrive.
            /// At least one event in it was lost before this subscription got it (pruned from the recent
            /// window, or dropped), and the range may include numbers that never had an event. `events`
            /// may be empty or hold events after `gap.to`. The client reloads its attention view, or
            /// treats the range as read; it never waits for it.
            Attention {
                sub_id: String,
                events: Vec<crate::attention::ChannelAttentionEvent>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "AttentionGap")]
                gap: Option<AttentionGap>,
            },
            /// The current host settings (answer for `subscribe_settings`).
            Settings {
                sub_id: String,
                /// Present when this feed serves another Pen-linked machine; absent for the local host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                settings: crate::settings::HostSettings,
                /// True when the host injects external MCP servers and `agentToolListing` into engine
                /// sessions (W4-3 Slice 2). Absent or `false` in Slice 1 so the UI shows an honest notice.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                external_mcp_injection_enabled: Option<bool>,
                /// Present while this host's settings file was not read as written (#5720): `settings` are then not
                /// (all) the file's own, and the host refuses every settings change. Absent from older hosts.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::HostSettingsReadIssue")]
                settings_read_issue: Option<crate::HostSettingsReadIssue>,
            },
            /// Drop every card held for this subscription; fresh cards follow. With `machine` (R-D): drop only that
            /// machine's cards and DROP that machine's `cursor.remotes` entry (the next `cards_caught_up` carries the
            /// new one; a client that resubscribes before it sends none for that machine); the local cards, the local
            /// cursor and the client's caught-up state are untouched. `epoch` is then the new generation of the host's
            /// projection of that machine. Sent only to a subscription with `includeRemote`, and only when that
            /// machine's entry cannot be served (another generation, ahead, or older than the host keeps), when a
            /// subscription that sent a cursor has no entry for that machine (for example it resubscribed before that
            /// machine's replay ended: it then gets this reset, then all of that machine's current cards), or when the
            /// machine left the mesh. A client
            /// that sets `includeRemote` must apply it to that machine only; a client that treats every `cards_reset`
            /// as a full reset must not set `includeRemote`. Order: never before the first `cards_caught_up` of a
            /// cursorless subscription; a subscription that sent a cursor gets, for each unservable machine, this reset
            /// first, then that machine's fresh cards, then its first `cards_caught_up` (local catch-up may interleave).
            /// Per machine, no card from before the reset comes after it. A machine that left the mesh gets one such
            /// reset with no cards after it, and the next fleet frame no longer lists it; one that leaves before the
            /// first `cards_caught_up` of a cursorless subscription is simply left out. A machine's own store changing
            /// epoch is never a reset: the host sends the differences as card_changed / card_removed.
            ///
            /// Every machine-scoped reset, live or on resume or for a machine that left, is followed by that machine's
            /// fresh cards (possibly none) and then a `cards_caught_up` carrying the whole cursor (for a machine that
            /// left, without an entry for it). So a client drops that machine's cards at the reset, as above, treats
            /// the machine as replaying, and ends the replay at the next `cards_caught_up`: the cards it got in
            /// between are that machine's current cards.
            CardsReset {
                sub_id: String,
                reason: ResetReason,
                epoch: Epoch,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// A changed (or, after a reset, current) card. `card.cardSeq` is the new cursor for this host's cards; for a
            /// card with `machine` set it is the host's seq in that machine's projection and never moves the local
            /// cursor (R-D).
            CardChanged {
                sub_id: String,
                card: Box<ThreadCard>,
            },
            /// Follows the requested cards. For initial snapshots it replaces page metadata
            /// before `cards_caught_up`. For one-shot reads this ends the reply without
            /// advancing the live cursor. Lookup and search return an empty page list.
            CardPage {
                sub_id: String,
                pages: Vec<crate::ProjectCardPage>,
                /// Merge `pages` into the ones held, each by its scope, and keep the others. A page with
                /// nothing remaining ends its scope. Sent at any time after a `foldDescendants`
                /// subscription's first answer ([crate::DESCENDANT_PAGES_CAPABILITY]). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                update: bool,
                /// When present, replace metadata only for this remote machine.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::push::read_node",
                    serialize_with = "crate::push::write_node"
                )]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 256),
                    regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
                )]
                node_id: Option<String>,
            },
            /// Exact thread counts per group of one machine (capability [crate::ZERO_IDLE_BOOTSTRAP_CAPABILITY]).
            /// A row replaces the row with the same `nodeId` and `groupKey`; `total` 0 removes it. `totals` and
            /// `groupCount` cover every group, also those without a row here. At most
            /// [crate::GROUP_ROLLUP_ROWS_MAX] rows.
            GroupRollups {
                sub_id: String,
                /// The linked machine these rows belong to; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::push::read_node",
                    serialize_with = "crate::push::write_node"
                )]
                #[ts(optional)]
                #[schemars(
                    with = "String",
                    length(min = 1, max = 256),
                    regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
                )]
                node_id: Option<String>,
                /// The store epoch `seq` and every `latestSeq` belong to. A new epoch always comes with `reset`.
                epoch: Epoch,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                seq: u64,
                /// Drop this machine's rows first. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                reset: bool,
                #[schemars(length(max = 500))]
                rows: Vec<crate::GroupRollupSummary>,
                totals: crate::GroupRollupCounts,
                group_count: u32,
                /// Threads whose unread state is not known yet. Omitted when zero.
                #[serde(default, skip_serializing_if = "crate::subscribe::project_cards::is_zero_u32")]
                #[ts(as = "Option<u32>", optional)]
                unread_pending: u32,
                /// Threads of a machine without this capability that these counts miss. Omitted when zero.
                #[serde(default, skip_serializing_if = "crate::subscribe::project_cards::is_zero_u32")]
                #[ts(as = "Option<u32>", optional)]
                omitted_count: u32,
                /// The machine is offline: these are its last known counts. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                stale: bool,
            },
            /// Several changed cards at once, each as one `card_changed` would carry it, in the order they
            /// would have gone (at most [crate::CARDS_CHANGED_MAX]). Sent only on a connection that turned
            /// coalescing on (`set_push`).
            CardsChanged {
                sub_id: String,
                #[schemars(length(min = 1, max = 256))]
                cards: Vec<ThreadCard>,
            },
            /// A deleted thread.
            CardRemoved {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                /// As `CardChanged`: with `machine` set, the host's seq in that machine's projection (R-D).
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                card_seq: u64,
            },
            /// The subscription holds everything up to `cursor`, which is the whole cursor (local and remotes); the
            /// client keeps the latest one it got. Later frames on the same subscription follow every live
            /// machine-scoped `cards_reset` (a reset on resume comes before the first one; see there) and may also
            /// come when a slow machine catches up: each carries the whole
            /// cursor and is never behind an earlier one on that subscription,
            /// meaning per entry: the local `cardSeq` and each machine's `cardSeq` never fall within the same epoch
            /// (a machine-scoped reset in between starts that machine over). The host batches them (never one per
            /// card). For a cursorless subscription with `includeRemote`, the first one comes only after the local
            /// store and every reachable machine have sent their cards (an unreachable machine counts as caught up with
            /// what the host holds for it, or nothing).
            CardsCaughtUp {
                sub_id: String,
                cursor: CardCursor,
                /// Remote machines whose cards the client gets only in part (R-D; the host caps each machine's
                /// projection): sorted by `nodeId`, no repeats, at most 256, absent when empty (null is invalid).
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    deserialize_with = "remote_list::deserialize",
                    serialize_with = "remote_list::serialize"
                )]
                #[ts(optional, as = "Option<Vec<RemoteCardsTruncated>>")]
                #[schemars(length(max = 256), extend("uniqueItems" = true))]
                remotes_truncated: Vec<RemoteCardsTruncated>,
                /// `true`: `cursor.remotes` lists only the machines whose entry moved since this subscription's
                /// previous `cards_caught_up`; the client replaces those entries (by `nodeId`) in the cursor it
                /// holds and keeps the rest. Sent only on a connection that turned coalescing on (`set_push`),
                /// where every flush of held cards ends with one `cards_caught_up`; never on the first one of a
                /// subscription, nor on the first one after a machine left it, after any `cards_reset` (this
                /// host's or a machine's) or after an answer for the client's cursor (those carry the whole
                /// cursor). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                delta: bool,
                /// Active host boot event-log lineage ID paired with `cursor`. Absent on older hosts.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                #[schemars(with = "String")]
                event_log_id: Option<String>,
            },
            /// The first frame of every PEER stream (R-D; lane C review 2026-11-30): sent exactly once by the peer router
            /// (path /mesh/cards over the Pen 2 service stream goat2) before any other frame. Never sent on the UI socket;
            /// a UI client that ever sees one ignores it. `hello` is the sender's protocol range and capabilities: a
            /// receiver whose range does not overlap refuses the link (logged), never attaches it partly; capabilities are
            /// an open set (an unknown flag is kept and ignored, a missing flag means not supported). `machine` is the
            /// sender's own MachineRef (its R-E device id; `name` is display only, nothing is keyed on it). The receiving
            /// host checks it and never takes it on trust: the stream is Pen-proved to the node it dialed, and a device id
            /// stays bound to the first node it arrived through (the host's disk-only binding table; trust on first use): a device id
            /// another node holds, a device id other than the one this node presented before, or a device id that already
            /// has a live link (the newer link is refused, both node ids logged) refuses the link, and the fleet shows a
            /// fleet alert of kind identity. A second mesh_hello, or any frame before it, closes the link; the receiver
            /// waits at most [crate::limits::MESH_HELLO_WAIT_SECS] for it. Unknown fields inside are ignored (mesh record,
            /// R-C3). Every identity refusal is logged with both Pen node ids; cards attach only after the check passes,
            /// under the bound device id. The identity alert names the refused Pen node with a fixed name, never the
            /// hello's machine or name (a refused hello's name is never shown). HostFrame is internally tagged, so a frame
            /// type this build does not know fails to decode: the peer client decodes each peer frame as a JSON value first
            /// and skips an unknown type (logged once per type), so the next additive peer frame does not break an older
            /// host (a catch-all variant is a lane C follow-up).
            MeshHello {
                hello: crate::MeshHello,
                machine: crate::MachineRef,
            },
            /// The first frame of every PHONE stream (R-D slice 4; M-A, M-B): sent exactly once by the phone router (GET /ws over
            /// the Pen 2 service stream goat2, dialled by a phone this machine lists) before any other frame. Never sent on the
            /// UI socket or a peer stream; a UI client that ever sees one ignores it. `hello` is the host's range of the phone
            /// wire (protocolVersion / minProtocolVersion, from 1) and its capabilities (an open set: an unknown flag is
            /// ignored, a missing one means not supported); a phone whose range does not overlap closes and asks for an update.
            /// `environmentId` and `label` are this machine's device id and name, the same values as the pairing answer's
            /// (one host function makes both): the phone compares environmentId with the one it saved when it paired and
            /// closes on a mismatch, and a phone whose pairing answer was lost (its stream ended after the person accepted)
            /// learns them here on its first connection as a listed client. `phoneId` is the phone's own listed id (the
            /// pairing answer's deviceId). A second phone_hello, or any frame before it, is a protocol error: the phone closes
            /// and dials again. Unknown fields are ignored on read (phone and host version apart).
            PhoneHello {
                hello: crate::MeshHello,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                push: Option<PhonePushTarget>,
                #[serde(
                    deserialize_with = "crate::machine::read_id",
                    serialize_with = "crate::machine::write_id"
                )]
                #[schemars(
                    length(min = 1, max = 256),
                    regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
                )]
                environment_id: String,
                #[serde(
                    deserialize_with = "crate::machine::read_text",
                    serialize_with = "crate::machine::write_text"
                )]
                #[schemars(
                    length(min = 1, max = 256),
                    regex(
                        pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
                    )
                )]
                label: String,
                #[serde(
                    deserialize_with = "crate::phone::read_phone_id",
                    serialize_with = "crate::phone::write_phone_id"
                )]
                #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
                phone_id: String,
                /// Pairing trust level assigned by this host. Absent on older hosts (absent-only).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::phone::read_opt_trust_level",
                    serialize_with = "crate::phone::write_opt_trust_level"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PhoneTrustLevel")]
                trust_level: Option<crate::PhoneTrustLevel>,
                /// Host-authoritative GOAT 1 scopes granted to this paired device session.
                /// Absent on older hosts (client falls back to legacy scopes); an explicit empty list
                /// grants zero scopes (fail-closed).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::phone::read_opt_scopes",
                    serialize_with = "crate::phone::write_opt_scopes"
                )]
                #[ts(optional)]
                #[schemars(schema_with = "crate::phone::scopes_schema")]
                scopes: Option<Vec<String>>,
            },
            /// Drop everything held for this thread; replay from the latest checkpoint follows.
            ThreadReset {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                reason: ResetReason,
                epoch: Epoch,
            },
            /// One finished log line.
            ThreadEvent {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                line: Box<LogLine>,
            },
            /// A batch of finished log lines sent during replay when the subscriber set `acceptBatches: true`.
            ThreadEventBatch {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                lines: Vec<LogLine>,
            },
            /// Live, non-stored usage; updated_at is host receipt time (v1 contextWindow.ts:46-90).
            ThreadUsage {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                #[ts(as = "crate::usage_schema::ThreadTokenUsageSnapshot")]
                #[schemars(with = "crate::usage_schema::ThreadTokenUsageSnapshot")]
                usage: crate::ThreadTokenUsageSnapshot,
                updated_at: String,
            },
            /// The thread's next-prompt suggestion, or `null` when it has none any more. Live and
            /// non-stored, latest only: the host sends it to the person's own UI sockets, and to a
            /// peer that asked for it on its thread stream, when it changes, and after
            /// `thread_caught_up` when the thread has one. A subscription resumed after a cursor also
            /// gets `null` then when there is none. A client that does not know this frame type
            /// ignores it.
            PromptSuggestion {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                suggestion: Option<crate::PromptSuggestion>,
            },
            /// The native subagents and workflows of the thread that run now, also after the turn
            /// that started them ended. Live and non-stored: each frame replaces the one before
            /// it, and changes in quick succession arrive as one frame. The host sends it to the
            /// person's own UI sockets (never to a peer) when something changes, and after
            /// `thread_caught_up` when work runs. A new subscription starts with none. A client
            /// that does not know this frame type ignores it.
            ThreadLiveWork {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                work: crate::ThreadLiveWork,
            },
            /// Replay done; live events follow.
            ThreadCaughtUp {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                cursor: ThreadCursor,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "InheritedHistory")]
                inherited_history: Option<InheritedHistory>,
                /// Snapshot/resync replaces native history in full, exactly as of `cursor` (never newer, so
                /// a resumed and a fresh subscription see the same list for the same cursor); live updates
                /// use the existing item and run frames.
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    with = "crate::log::native_agent_fields::list"
                )]
                #[ts(optional, as = "Option<Vec<crate::NativeAgentSummary>>")]
                #[schemars(with = "Vec<crate::NativeAgentSummary>", length(max = 256))]
                native_agents: Vec<crate::NativeAgentSummary>,
                #[serde(
                    default,
                    skip_serializing_if = "crate::log::native_agent_fields::is_zero"
                )]
                #[ts(optional, as = "Option<u32>")]
                native_agents_truncated: u32,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::log::native_agent_fields::seq_opt"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64")]
                native_agents_from: Option<u64>,
                /// The newest turn that finished, exactly as of `cursor` like the native history
                /// ([crate::Fold::last_settled_turn_id]): a client that resumed from kept lines, or
                /// got a truncated replay, knows it without older lines. Absent when no turn has
                /// finished, when unknown, and on older hosts.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::RunId")]
                last_settled_turn_id: Option<crate::RunId>,
                /// Which rule chose where this host's fresh replay starts. A client keeping a thread's
                /// lines across restarts stores the value with them and, when a later `thread_caught_up`
                /// for a subscription it resumed from a cursor carries another value, drops those lines
                /// and subscribes again without a cursor: lines kept under an older rule may miss what
                /// the current one sends (G28: 1 = a fresh replay opens with the latest turns, not only
                /// the last run-end checkpoint). Absent = 0, the rule before this field. Absent-only.
                #[serde(
                    default,
                    skip_serializing_if = "crate::log::native_agent_fields::is_zero"
                )]
                #[ts(optional, as = "Option<u32>")]
                replay_rule: u32,
                /// Thread card as of `cursor`, sent when a compact fresh replay truncated before the
                /// newest checkpoint or `thread.created` line so the client keeps full thread metadata
                /// without scanning older history. Absent-only.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ThreadCard")]
                card: Option<Box<crate::ThreadCard>>,
                /// Thread fold as of `cursor`, paired with `card` when a compact fresh replay truncated
                /// before a checkpoint or `thread.created`, carrying active run state and open requests
                /// opened before the compact tail window. Absent-only.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::Fold")]
                fold: Option<Box<crate::Fold>>,
                /// Settled turns this replay folded, oldest first: only on a fresh or reset replay of a
                /// subscription with `foldSettledTurns: true`, and absent when nothing was folded.
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<crate::FoldedTurnDigest>>")]
                #[schemars(length(max = 50))]
                folded_turns: Vec<crate::FoldedTurnDigest>,
                /// Omitted sequence boundary when an over-budget replay delivered the latest window first.
                /// Clients can fetch older slices inside `fromSeq..=toSeq` via `history_backfill`.
                /// Absent when no gap was introduced (older hosts and clients ignore it).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ReplayGap")]
                replay_gap: Option<ReplayGap>,
                /// Active host boot event-log lineage ID paired with `cursor`. Absent on older hosts.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                #[schemars(with = "String")]
                event_log_id: Option<String>,
            },
            /// Live desktop tab ownership, never logged.
            BrowserTabOwner {
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                tab_id: String,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(type = "number")]
                #[schemars(with = "u64")]
                generation: u64,
                owner: BrowserTabOwner,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(type = "number")]
                #[schemars(with = "u64")]
                sequence: u64,
                /// Redacted navigation metadata, present only for an agent-owned tab.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "present_owner_metadata"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                #[schemars(length(max = 4096))]
                title: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "present_owner_metadata"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                #[schemars(length(max = 4096))]
                url: Option<String>,
                /// True on a closing transition; the tab is absent from later replays.
                #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
                #[ts(as = "Option<bool>", optional)]
                closed: bool,
            },
            /// Marks the end of the complete owner replay for this subscription.
            BrowserTabOwnersCaughtUp {
                sub_id: String,
                thread_id: ThreadId,
                /// Identifies this host's owner sequence lifetime; missing on older hosts.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                owner_epoch: Option<String>,
                /// True when this replay named every open tab the host knows for the thread, in the
                /// desktop and in the headless browser, so one of those it did not name is closed. Tabs
                /// in another browser engine (the person's own Chrome) are never in the replay, and it
                /// says nothing about them. Missing when the list may be short, and on older hosts,
                /// whose replay leaves headless tabs out: a client then removes nothing.
                #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
                #[ts(as = "Option<bool>", optional)]
                tabs_complete: bool,
            },
            /// Ephemeral cursor state, never written to goat.jsonl or the card: latest only per
            /// (threadId, snapshot.identity.targetId). Delivered to connections subscribed with
            /// `subscribe_thread`; after `thread_caught_up` the host sends each live target's current
            /// snapshot so reconnects redraw, without a new subscription command. The host coalesces
            /// each target to at most one frame per animation tick (about 30/s). When a run or target
            /// ends it sends a final `hidden` snapshot so stale cursors do not linger on reconnect.
            /// Surfaces own ordering by identity generation and sequence.
            AgentCursor {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                snapshot: crate::AgentCursorSnapshot,
            },
            /// A tool item that started and is still running (v1 turn item with status `running`), so its
            /// row can show live output (`text_append` with `streamKind` `command_output`). Not stored.
            /// Contract for the forwarding host (not sent yet; P3-R builds the forwarding, owner decision):
            /// send it when a tool item starts, resend it for every still-running item on subscribe and
            /// resync, like streaming text; `item.completed` with the same item id supersedes it (the UI
            /// drops the live item).
            ItemStarted {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                item: crate::TurnItem,
            },
            /// Append-only streaming text for an unfinished item. Not stored. `offset` counts UTF-16
            /// code units (JavaScript `string.length`) into the item's whole stream; one append never
            /// splits a UTF-16 surrogate pair.
            ///
            /// `replace: true` (absent otherwise, never `false` or null): drop your copy of this item and
            /// keep `text` as the stream from `offset` on; the units before `offset` were dropped by the
            /// host. The host sends one on subscribe and on a resync (the first append for each streaming
            /// item, after a reconnect or a resumed overflow too), for a `resync_item`, and when a
            /// subscriber fell too far behind on a `command_output` item. Only `command_output` streams
            /// get a non-zero `offset` on a replace append (the host keeps their last
            /// [crate::limits::COMMAND_OUTPUT_TAIL_UTF16] units; offset > 0 means earlier output is not
            /// shown); every other kind replays from 0. The tail size, the live-command count and the
            /// far-behind threshold are host limits in limits.rs, not wire rules.
            ///
            /// An ordinary append continues the stream: at `offset` == your base + length append it, below
            /// that skip the units you already hold, above it resync (`resync_item`).
            ///
            /// Versions: a client that ignores `replace` reads a replace append with offset > 0 as a gap,
            /// resyncs, gets the same replace back and loops. So a host sends a replace with offset > 0
            /// only to a client that understands it: the UI built with that host, or a mesh peer that
            /// announced support (MeshHello capability). For any other client it re-bases that item: it
            /// sends the kept tail at offset 0 and subtracts the dropped prefix from that item's later
            /// offsets, so an older client sees the tail as the whole stream and never resyncs in a loop.
            TextAppend {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                sub_id: String,
                thread_id: ThreadId,
                item_id: ItemId,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                offset: u64,
                /// Omitted for assistant_text, which is the default.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                stream_kind: Option<ContentStreamKind>,
                text: String,
                /// See above: present only as `true`.
                #[serde(
                    default,
                    skip_serializing_if = "crate::serde_util::is_false",
                    deserialize_with = "crate::serde_util::true_when_present"
                )]
                #[ts(type = "true", optional)]
                #[schemars(schema_with = "crate::serde_util::true_schema")]
                replace: bool,
            },
            /// Answer to [ClientFrame::ReadPage], oldest line first.
            Page {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                thread_id: ThreadId,
                lines: Vec<LogLine>,
                has_more: bool,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "InheritedHistory")]
                inherited_history: Option<InheritedHistory>,
                /// The log epoch these lines were read from, so a client can tell a saved page of a rewritten
                /// thread from this one. Absent from older hosts, and when the thread was rewritten during the read.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Epoch")]
                epoch: Option<Epoch>,
            },
            /// Answer to [ClientFrame::FindInThread]: compact match coordinates in projected display order.
            ThreadFindMatches {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                thread_id: ThreadId,
                matches: Vec<crate::ThreadFindMatchCoord>,
                /// Total matches counted across the scanned persisted log (may exceed `matches.len()` when `truncated`).
                total: u32,
                /// True when `matches` hit the response byte budget before listing all `total` coordinates.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                truncated: bool,
                /// True when inherited fork ancestry could not be completely scanned (e.g. missing parent log).
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                incomplete: bool,
                /// Last persisted own-thread log seq scanned, for client live-tail merge.
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                scanned_through_seq: u64,
            },
            /// Answer to [ClientFrame::HistoryBackfill], oldest line first within `[fromSeq, beforeSeq)`.
            HistoryBackfill {
                /// Forwarded origin; absent for this host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::MachineRef")]
                machine: Option<crate::MachineRef>,
                req_id: String,
                thread_id: ThreadId,
                lines: Vec<LogLine>,
                has_more: bool,
                /// Next exclusive upper sequence bound (`beforeSeq`) to continue filling the gap,
                /// absent when the requested `[fromSeq, beforeSeq)` range is exhausted.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_nonnull"
                )]
                #[ts(optional, as = "Option<u64>")]
                #[schemars(with = "u64")]
                next_before_seq: Option<u64>,
                /// The log epoch these lines were read from, as on [HostFrame::Page]. Absent from older hosts, and when
                /// the thread was rewritten during the read.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Epoch")]
                epoch: Option<Epoch>,
            },
        }
    };
}
