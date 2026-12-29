//! ClientFrame variants (thread edits/memory split, part 2 of 2): memory commands and subscriptions.

macro_rules! client_frame_memory {
    ($($variants:tt)*) => {
        client_frame_remote_access! {
            $($variants)*
            /// Subscribe to live memory subsystem and Pen memory sync status snapshots.
            SubscribeMemory {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// List memory files in the local memory store.
            MemoryListFiles {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                prefix: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                include_conflicts: Option<bool>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Read one memory file document, optionally with revision history.
            MemoryReadFile {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                path: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                include_history: Option<bool>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Write or update a memory file with optimistic concurrency and shrink protection.
            MemoryWriteFile {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                path: String,
                content: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                base_revision: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                allow_shrink: Option<bool>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Search memory files with optional scope, project, thread, and result limit filters.
            MemorySearch {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                query: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                scope: Option<crate::MemoryScope>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                project_key: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                thread_id: Option<crate::ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                limit: Option<u32>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Forget matching memory entries and emit a replicated tombstone.
            MemoryForget {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                memory_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                sentence: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                source_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                path: Option<String>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Trigger an immediate Pen memory sync round with all peers or one target device.
            MemorySyncNow {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                device_id: Option<String>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Compact the memory history, sync journal, and inbox storage.
            MemoryCompact {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Rebuild the derived memory FTS search index from disk.
            MemoryRebuildIndex {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// List the external read-only markdown folders (Memory v3) and their index status.
            MemoryExternalSources {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Register a local markdown folder as a read-only memory source (a person's action:
            /// validated fail-closed on the owning host, then indexed; files are never modified).
            MemoryExternalSourceAdd {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Absolute folder path on the owning machine.
                #[schemars(length(min = 1, max = 4096))]
                path: String,
                /// Display label; defaults to the folder name.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(max = 120))]
                label: Option<String>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Re-index one external folder now (incremental).
            MemoryExternalSourceRefresh {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Registered source id (`src-<hex>`).
                #[schemars(length(min = 1, max = 64))]
                source_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Unregister one external folder and purge its index rows (files on disk untouched).
            MemoryExternalSourceRemove {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Registered source id (`src-<hex>`).
                #[schemars(length(min = 1, max = 64))]
                source_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Trigger an immediate memory consolidation (dreaming) run, optionally as a dry run.
            MemoryDreamNow {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                dry_run: Option<bool>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Cancel an in-flight memory consolidation (dreaming) run.
            MemoryCancelDream {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Read the staged MEMORY.md dreaming proposal awaiting review.
            MemoryDreamPending {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Approve or dismiss the staged MEMORY.md dreaming proposal.
            MemoryDreamResolve {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                approve: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                expected_run_id: Option<String>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Read one turn's structured memory receipt.
            #[serde(deserialize_with = "closed_memory_turn_receipt")]
            #[schemars(extend("additionalProperties" = false))]
            MemoryTurnReceipt {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: crate::ThreadId,
                #[schemars(length(min = 1, max = 256))]
                turn_id: String,
                /// Route to the thread owner when remoteMergeAndReceipts is advertised.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Approve and commit the staged `MEMORY.md` dreaming proposal.
            MemoryApprovePendingL1 {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                run_id: Option<String>,
            },
            /// Reject and discard the staged `MEMORY.md` dreaming proposal without modifying `MEMORY.md`.
            MemoryRejectPendingL1 {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                run_id: Option<String>,
            },
            /// List recorded memory mutation history runs, optionally filtered by limit and kind.
            MemoryListHistoryRuns {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                limit: Option<u32>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                kind: Option<MemoryHistoryRunKind>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Revert a recorded memory history run, optionally scoped to a single file path.
            MemoryRevertRun {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                run_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                path: Option<String>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Remove a memory page revertibly: its pre-image is pinned in `.history/` and a revertible
            /// `remove` run is recorded (Permanent Forget is `memory_forget`). `baseRevision`, when given,
            /// must match the current revision.
            MemoryRemoveFile {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                path: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                base_revision: Option<String>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Run a local semantic memory lifecycle action.
            MemorySemanticAction {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                action: String,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Preview the effective memory prompt assembled for the host or a specific bot.
            MemoryEffectivePrompt {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                bot_id: Option<String>,
                /// Settings > Memory for another Pen-linked machine (only sent when
                /// `host_status.remoteMemory`): that machine's memory store answers.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
        }
    };
}
