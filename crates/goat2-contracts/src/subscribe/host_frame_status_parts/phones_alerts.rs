//! HostFrame phone pairing, machine check, and alert variants, split from host_frame_status.rs.

macro_rules! host_frame_status_phones_alerts {
    ($($variants:tt)*) => {
        host_frame_cards_threads! {
            $($variants)*
            /// This machine's paired phones, whole, on subscribe_phones and on every change (R-D); at most 8, sorted by id.
            /// Local UI socket only. Closed: an unknown member is refused.
            #[serde(deserialize_with = "closed_phones")]
            #[schemars(extend("additionalProperties" = false))]
            Phones {
                sub_id: String,
                #[serde(
                    deserialize_with = "crate::phone::read_phones",
                    serialize_with = "crate::phone::write_phones"
                )]
                #[schemars(length(max = 8), extend("uniqueItems" = true))]
                phones: Vec<crate::PhoneRow>,
            },
            /// A phone that scanned this machine's QR waits for the person (R-D): show `code` and ask them to compare it
            /// with the phone, then answer_phone_pairing. `name` and `platform` are what the phone sent (display only).
            /// `inviteId` names the QR it used, so a stale QR can be dropped. Ended by phone_pairing_ended. Local UI only.
            /// Closed: an unknown member is refused.
            #[serde(deserialize_with = "closed_phone_pairing")]
            #[schemars(extend("additionalProperties" = false))]
            PhonePairing {
                sub_id: String,
                #[serde(
                    deserialize_with = "crate::phone::read_phone_id",
                    serialize_with = "crate::phone::write_phone_id"
                )]
                #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
                pairing_id: String,
                #[serde(
                    deserialize_with = "crate::phone::read_invite_id",
                    serialize_with = "crate::phone::write_invite_id"
                )]
                #[schemars(regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
                invite_id: String,
                #[serde(
                    deserialize_with = "crate::phone::read_code",
                    serialize_with = "crate::phone::write_code"
                )]
                #[schemars(regex(pattern = r"^[0-9]{6}$"))]
                code: String,
                #[serde(
                    deserialize_with = "crate::phone::read_name",
                    serialize_with = "crate::phone::write_name"
                )]
                #[schemars(
                    length(min = 1, max = 64),
                    regex(
                        pattern = r"^[^\u0000-\u001f\u007f-\u009f\u2028\u2029\s](?:[^\u0000-\u001f\u007f-\u009f\u2028\u2029]*[^\u0000-\u001f\u007f-\u009f\u2028\u2029\s])?$"
                    )
                )]
                name: String,
                #[serde(
                    deserialize_with = "crate::phone::read_platform",
                    serialize_with = "crate::phone::write_platform"
                )]
                #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9._-]{0,31}$"))]
                platform: String,
                #[serde(
                    deserialize_with = "crate::phone::read_time",
                    serialize_with = "crate::phone::write_time"
                )]
                #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
                expires_at: String,
            },
            /// A pairing ended, however it ended (R-D): accepted or declined (here or in another window), expired, or full
            /// (accepting would list a ninth phone). The pairing dialog closes on it. Local UI only. Closed: an unknown member
            /// is refused.
            #[serde(deserialize_with = "closed_phone_pairing_ended")]
            #[schemars(extend("additionalProperties" = false))]
            PhonePairingEnded {
                sub_id: String,
                #[serde(
                    deserialize_with = "crate::phone::read_phone_id",
                    serialize_with = "crate::phone::write_phone_id"
                )]
                #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
                pairing_id: String,
                outcome: crate::PhonePairingOutcome,
            },
            /// This machine's live phone invite stopped pairing (#5642): a QR that shows `inviteId` can no longer pair a
            /// phone, so the pairing panel drops it (and says so when it was `replaced`). Sent after the
            /// phone_pairing_ended of every pairing still waiting on it. A feed that fell behind sends again the ends the host
            /// still keeps (the last 64, none older than an invite's lifetime), so a client ignores an inviteId it already has.
            /// Never carries the QR text. Local UI only; older clients drop the unknown frame type. Closed: an unknown
            /// member is refused.
            #[serde(deserialize_with = "closed_phone_invite_ended")]
            #[schemars(extend("additionalProperties" = false))]
            PhoneInviteEnded {
                sub_id: String,
                #[serde(
                    deserialize_with = "crate::phone::read_invite_id",
                    serialize_with = "crate::phone::write_invite_id"
                )]
                #[schemars(regex(pattern = r"^[A-Za-z0-9_-]{16}$"))]
                invite_id: String,
                reason: crate::PhoneInviteEndReason,
            },
            /// A phone checks this machine: the digits that the person compares with the phone. Only in the feed of this
            /// computer's own window, never in one of a browser. There is no answer to it, the phone decides.
            #[serde(rename_all = "camelCase")]
            MachineCheckCode {
                sub_id: String,
                run_id: String,
                phone_name: String,
                code: String,
                /// Unix milliseconds.
                expires_at: i64,
            },
            /// The check is over, or it took too long.
            #[serde(rename_all = "camelCase")]
            MachineCheckEnded { sub_id: String, run_id: String },
            /// A notification became stale on every surface (N-2): a request resolved or a thread was read
            /// somewhere. Host-wide and unsolicited (no subId), sent only to connections that sent
            /// `set_client_presence`; older clients drop the unknown frame type. `requestId` is set for
            /// `request_resolved`. `threadOpenAsks` is the thread's open asks after the change: a client
            /// closes the thread's ask banners only at 0, and on `thread_read` only its non-ask banners.
            /// `badgeCount` is the host's needs-you count now, when known. `sequence` grows per host run.
            NotificationDismissed {
                sequence: u64,
                thread_id: crate::ThreadId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                request_id: Option<crate::RequestId>,
                reason: crate::NotificationDismissReason,
                thread_open_asks: u32,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                badge_count: Option<u32>,
            },
            /// Real-time alert emitted to Desktop UI and connected Owner phones when an ephemeral
            /// QR-approved temporary web session starts on this host (never sent to temporary web
            /// sessions themselves).
            TemporaryWebSessionAlert {
                alert: crate::TemporaryWebSessionAlert,
            },
        }
    };
}
