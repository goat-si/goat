//! HostFrame variants, part 1 of 3: project clones, storage cleanup, artifacts, fleet, memory status, usage, host status and phones.
//! Each part appends its variants and passes them on; the last part calls host_frame_enum! in subscribe.rs.

macro_rules! host_frame_status {
    ($($variants:tt)*) => {
        host_frame_status_core! {
            $($variants)*
            ProjectClones {
                sub_id: String,
                clones: Vec<crate::ProjectCloneSnapshot>,
            },
            /// Latest cleanup report; omitted when no report has been made.
            #[serde(deserialize_with = "closed_storage_cleanup_report")]
            #[schemars(extend("additionalProperties" = false))]
            StorageCleanupReport {
                sub_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::storage_cleanup::StorageCleanupReport")]
                report: Option<crate::storage_cleanup::StorageCleanupReport>,
            },
            /// The latest cleanup run on this host and its progress (lane WC), on the storage cleanup
            /// subscription: after the report frame on subscribe once a run started, then on every change
            /// (at most about twice a second while it runs). Older clients drop the unknown frame type.
            #[serde(deserialize_with = "closed_storage_cleanup_run")]
            #[schemars(extend("additionalProperties" = false))]
            StorageCleanupRun {
                sub_id: String,
                run: crate::storage_cleanup::StorageCleanupRun,
            },
            /// A durable artifact changed (GOAT Artifacts P1-B), on a `subscribe_artifacts` subscription
            /// only: its record after a create, update or promote, or as it was when it was deleted
            /// (`deleted`). Metadata only, never artifact text. Sent only to a client that subscribed, so
            /// an older client never meets this frame type.
            #[serde(deserialize_with = "closed_artifact_updated")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactUpdated {
                sub_id: String,
                artifact: crate::ArtifactRecord,
                /// True when the artifact was deleted. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                deleted: bool,
            },
            /// Entire live fleet snapshot, sent on subscribe and whenever it changes; never stored.
            Fleet {
                sub_id: String,
                snapshot: crate::FleetSnapshot,
            },
            /// Initial compact fleet summary snapshot (`subscribe_fleet_summary`); never stored.
            FleetSummary {
                sub_id: String,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                seq: u64,
                machines: Vec<crate::FleetMachineSummary>,
                alert_count: u32,
                /// The fleet's Home (Hub) machine node id once the control record has set Home
                /// (`FleetSnapshot.home.nodeId`, #6216); absent when there is none. Null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                home_node_id: Option<String>,
            },
            /// Incremental delta for a compact fleet summary subscription; never stored.
            FleetDelta {
                sub_id: String,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                seq: u64,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<crate::FleetMachineSummary>>")]
                updated: Vec<crate::FleetMachineSummary>,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<String>>")]
                removed: Vec<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "u32")]
                alert_count: Option<u32>,
                /// Home (Hub) changed (#6216): a node id when it is set or moved, null when it was
                /// cleared; absent when it did not change.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nullable"
                )]
                #[ts(optional, as = "Option<Option<String>>")]
                #[schemars(with = "Option<String>")]
                home_node_id: Option<Option<String>>,
            },
            /// Every machine's provider limits for `subscribe_fleet_usage`, sent once on subscribe (lane
            /// goat2_p6_fleet_usage); never stored. Machines sorted by node id.
            FleetUsage {
                sub_id: String,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                seq: u64,
                machines: Vec<crate::FleetMachineUsage>,
            },
            /// The machines whose limits changed since the last `fleet_usage` / `fleet_usage_delta` of this
            /// subscription (`updated`, each whole) and the node ids that no longer have readings
            /// (`removed`); never stored. `seq` goes up by one per frame.
            FleetUsageDelta {
                sub_id: String,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64")]
                seq: u64,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<crate::FleetMachineUsage>>")]
                updated: Vec<crate::FleetMachineUsage>,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<String>>")]
                removed: Vec<String>,
            },
            /// Live memory subsystem and Pen sync status snapshot, sent on subscribe and on change.
            MemoryStatus {
                sub_id: String,
                status: crate::MemoryStatusSnapshot,
            },
            /// Multi-window usage ledger snapshot, sent on `subscribe_usage` and on change.
            Usage {
                sub_id: String,
                #[ts(as = "crate::usage_schema::UsageLedgerSnapshot")]
                #[schemars(with = "crate::usage_schema::UsageLedgerSnapshot")]
                snapshot: Box<crate::UsageLedgerSnapshot>,
            },
        }
    };
}
