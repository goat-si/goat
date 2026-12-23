package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.CacheReadClass
import expo.modules.goatpenrs.core.CacheShellHandle
import expo.modules.goatpenrs.core.CacheWriteClass
import expo.modules.goatpenrs.core.ComposerOutboxHandle
import expo.modules.goatpenrs.core.ConversationCache
import expo.modules.goatpenrs.core.FfiActivityBucket
import expo.modules.goatpenrs.core.FfiActivityItem
import expo.modules.goatpenrs.core.FfiClientSurface
import expo.modules.goatpenrs.core.FfiComposerDraftKey
import expo.modules.goatpenrs.core.FfiComposerDraftState
import expo.modules.goatpenrs.core.FfiComposerInteractionMode
import expo.modules.goatpenrs.core.FfiComposerModelSelection
import expo.modules.goatpenrs.core.FfiLegacyImportSources
import expo.modules.goatpenrs.core.FfiMarkdownNodeKind
import expo.modules.goatpenrs.core.FfiMarkdownSnapshot
import expo.modules.goatpenrs.core.FfiMigrationPhase
import expo.modules.goatpenrs.core.FfiNativeClientChange
import expo.modules.goatpenrs.core.FfiNativeLifecycleReport
import expo.modules.goatpenrs.core.FfiNativeQuiesceReport
import expo.modules.goatpenrs.core.FfiNeedsYouReason
import expo.modules.goatpenrs.core.FfiOutboxEntry
import expo.modules.goatpenrs.core.FfiOutboxEntryKind
import expo.modules.goatpenrs.core.FfiOutboxEntryStatus
import expo.modules.goatpenrs.core.FfiReasoningEffort
import expo.modules.goatpenrs.core.FfiRpcOutboundFrame
import expo.modules.goatpenrs.core.FfiShellCardBucketCount
import expo.modules.goatpenrs.core.FfiShellCardCountFilter
import expo.modules.goatpenrs.core.FfiShellCardCounts
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.NativeComposerDraftRecord
import si.goat.mobile.core.rpc.NativeThreadBaselineRecord
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadsShellMachineCounts

/**
 * Pure compile-time mappers and subsystem backend adapters from `expo.modules.goatpenrs.core.*`
 * UniFFI types into pure-Kotlin Android core models (zero reflection, 100% R8-safe).
 */
internal object DirectNativeClientMappers {

    fun toFfiSurface(surface: NativeClientSurface): FfiClientSurface = when (surface) {
        NativeClientSurface.Workspace -> FfiClientSurface.Workspace
        NativeClientSurface.Background -> FfiClientSurface.Background
        is NativeClientSurface.Thread -> FfiClientSurface.Thread(surface.environmentId, surface.threadId)
        is NativeClientSurface.Review -> FfiClientSurface.Review(surface.environmentId, surface.threadId)
        is NativeClientSurface.Terminal -> FfiClientSurface.Terminal(
            surface.environmentId,
            surface.threadId,
            surface.sessionId,
        )
        is NativeClientSurface.Bot -> FfiClientSurface.Bot(surface.environmentId, surface.botId)
    }

    fun mapOutboundFrame(raw: FfiRpcOutboundFrame): NativeRpcOutboundFrame = NativeRpcOutboundFrame(
        environmentId = raw.environmentId,
        socketId = raw.socketId,
        attachmentEpoch = raw.attachmentEpoch.toLong(),
        requestId = raw.requestId,
        clientRequestId = raw.clientRequestId,
        subscriptionId = raw.subscriptionId,
        payloadJson = raw.payloadJson,
    )

    fun mapClientChange(raw: FfiNativeClientChange): NativeClientChange = when (raw) {
        is FfiNativeClientChange.VisibleThreadDelta -> NativeClientChange(
            kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
            environmentId = raw.environmentId,
            threadId = raw.threadId,
            itemId = raw.itemId,
            text = raw.text,
            isFinal = raw.isFinal,
            streamKind = raw.streamKind?.takeIf { it.isNotBlank() },
            replace = raw.replace,
            machineNodeId = raw.machineNodeId?.takeIf { it.isNotBlank() },
            revision = raw.revision.toLong(),
        )
        is FfiNativeClientChange.InboxSummaryUpdated -> NativeClientChange(
            kind = NativeChangeKind.INBOX_SUMMARY_UPDATED,
            needsYouCount = raw.needsYouCount.toInt(),
            runningCount = raw.runningCount.toInt(),
            unreadDoneCount = raw.unreadDoneCount.toInt(),
            totalUnreadCount = raw.totalUnreadCount.toInt(),
            revision = raw.revision.toLong(),
        )
        is FfiNativeClientChange.WorkspaceInvalidated -> NativeClientChange(
            kind = NativeChangeKind.WORKSPACE_INVALIDATED,
            environmentId = raw.environmentId,
            revision = raw.revision.toLong(),
        )
        is FfiNativeClientChange.SocketStateChanged -> NativeClientChange(
            kind = NativeChangeKind.SOCKET_STATE_CHANGED,
            environmentId = raw.environmentId,
            socketId = raw.socketId,
            connected = raw.connected,
            attachmentEpoch = raw.attachmentEpoch.toLong(),
            closeCode = raw.closeCode?.toInt(),
            revision = raw.revision.toLong(),
        )
        is FfiNativeClientChange.RpcResponseReceived -> {
            val (numericCode, textCode) = UniFFINativeClientParsers.normalizeRpcErrorCode(raw.errorCode)
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                environmentId = raw.environmentId,
                requestId = raw.requestId,
                method = raw.method,
                ok = raw.ok,
                resultJson = raw.resultJson,
                errorCode = numericCode,
                errorCodeText = textCode,
                errorMessage = raw.errorMessage?.takeIf { it.isNotBlank() },
                revision = raw.revision.toLong(),
            )
        }
        is FfiNativeClientChange.RpcProgressReceived -> NativeClientChange(
            kind = NativeChangeKind.RPC_PROGRESS_RECEIVED,
            environmentId = raw.environmentId,
            requestId = raw.requestId,
            method = raw.method,
            revision = raw.revision.toLong(),
        )
        is FfiNativeClientChange.OutboxDelivered -> NativeClientChange(
            kind = NativeChangeKind.OUTBOX_DELIVERED,
            clientRequestId = raw.clientRequestId,
            revision = raw.revision.toLong(),
        )
        is FfiNativeClientChange.ResyncRequested -> NativeClientChange(
            kind = NativeChangeKind.RESYNC_REQUESTED,
            environmentId = "",
            threadId = raw.threadId,
            itemId = raw.itemId,
            revision = raw.revision.toLong(),
        )
    }

    /** Null for an entry the computer confirmed. It waits for nothing, so no screen may show it as queued. */
    fun mapWaitingOutboxEntry(raw: FfiOutboxEntry): NativeOutboxEntryRecord? =
        if (raw.status == FfiOutboxEntryStatus.DELIVERED) null else mapOutboxEntry(raw)

    fun mapOutboxEntry(raw: FfiOutboxEntry): NativeOutboxEntryRecord = NativeOutboxEntryRecord(
        entryId = raw.entryId,
        clientRequestId = raw.clientRequestId,
        environmentId = raw.environmentId,
        threadId = raw.scopeId,
        payloadJson = raw.payloadJson,
        status = when (raw.status) {
            FfiOutboxEntryStatus.IN_FLIGHT -> OutboxStatus.SENDING
            FfiOutboxEntryStatus.FAILED_PERMANENT -> OutboxStatus.FAILED
            // A confirmed entry is on its way out. It can no longer be edited or cancelled.
            FfiOutboxEntryStatus.DELIVERED -> OutboxStatus.SENDING
            FfiOutboxEntryStatus.QUEUED, FfiOutboxEntryStatus.RETRY_SCHEDULED -> OutboxStatus.QUEUED
        },
        kind = if (raw.kind == FfiOutboxEntryKind.OFFLINE_APPROVAL) {
            NativeOutboxKind.OFFLINE_APPROVAL
        } else {
            NativeOutboxKind.THREAD_MESSAGE
        },
        lastError = raw.lastError,
    )

    fun mapActivityItem(raw: FfiActivityItem): NativeActivityItemRecord {
        val bucket = when (raw.bucket) {
            FfiActivityBucket.NEEDS_YOU -> InboxBucket.NEEDS_YOU
            FfiActivityBucket.RUNNING -> InboxBucket.RUNNING
            FfiActivityBucket.SNOOZED -> InboxBucket.SNOOZED
            else -> InboxBucket.UNREAD_DONE
        }
        val kind = when {
            FfiNeedsYouReason.PENDING_APPROVAL in raw.needsYouReasons -> InboxItemKind.APPROVAL
            FfiNeedsYouReason.PENDING_USER_INPUT in raw.needsYouReasons -> InboxItemKind.QUESTION
            FfiNeedsYouReason.ACTIONABLE_PROPOSED_PLAN in raw.needsYouReasons -> InboxItemKind.DECISION
            // The request belongs to a child thread, so it is answered there and not on this row.
            FfiNeedsYouReason.PENDING_SUBAGENT_REQUEST in raw.needsYouReasons -> InboxItemKind.DECISION
            FfiNeedsYouReason.PENDING_GUEST_MESSAGE in raw.needsYouReasons -> InboxItemKind.MENTION
            FfiNeedsYouReason.RUN_FAILED in raw.needsYouReasons ||
                FfiNeedsYouReason.RUNTIME_ERROR in raw.needsYouReasons -> InboxItemKind.FAILURE
            bucket == InboxBucket.RUNNING -> InboxItemKind.RUN_ACTIVE
            else -> InboxItemKind.RUN_DONE
        }
        return NativeActivityItemRecord(
            environmentId = raw.key.environmentId,
            itemId = raw.key.itemId,
            title = raw.title.ifEmpty { "Attention needed" },
            bucket = bucket,
            kind = kind,
            requiresAction = bucket == InboxBucket.NEEDS_YOU,
            isUnread = raw.isUnread,
            lastActivityAtMs = raw.lastActivityAtMs.toLong(),
        )
    }

    fun mapLifecycleReport(raw: FfiNativeLifecycleReport): NativeLifecycleReport =
        NativeLifecycleReport(lifecycleGeneration = raw.lifecycleGeneration.toLong())

    fun mapQuiesceReport(raw: FfiNativeQuiesceReport): NativeQuiesceReport =
        UniFFINativeClientParsers.buildQuiesceReport(
            openAfter = raw.totalOpenConnectionsAfter.toInt(),
            activeTxAfter = raw.totalActiveTransactionsAfter.toInt(),
            safe = raw.safeToSuspend,
        )

    fun extractMarkdownText(snapshot: FfiMarkdownSnapshot?): String? {
        if (snapshot == null || snapshot.finished) return null
        val sb = StringBuilder()
        for (blocks in listOf(snapshot.committedBlocks, snapshot.tailBlocks)) {
            for (block in blocks) {
                for (node in block.nodes) {
                    val extracted = when (val kind = node.kind) {
                        is FfiMarkdownNodeKind.Paragraph -> kind.text.text.takeIf { it.isNotEmpty() }
                        is FfiMarkdownNodeKind.Heading -> kind.text.text.takeIf { it.isNotEmpty() }
                        is FfiMarkdownNodeKind.CodeBlock -> kind.code.takeIf { it.isNotEmpty() }
                        else -> null
                    }
                    if (!extracted.isNullOrEmpty()) {
                        if (sb.isNotEmpty()) sb.append('\n')
                        sb.append(extracted)
                    }
                }
            }
        }
        return sb.toString().ifEmpty { null }
    }

    fun buildShellSummary(
        globalCounts: FfiShellCardCounts,
        shellCache: CacheShellHandle,
    ): NativeShellSummaryRecord {
        val globalStatus = aggregateBuckets(globalCounts.byStatus)
        val envBuckets = globalCounts.byEnvironment
        val machines = LinkedHashMap<String, ThreadsShellMachineCounts>(envBuckets.size)
        if (envBuckets.size == 1) {
            val envId = envBuckets[0].key
            if (envId.isNotBlank()) {
                machines[envId] = toMachineCounts(envId, envBuckets[0].count.toLong(), globalStatus)
            }
        } else if (envBuckets.size > 1) {
            for (bucket in envBuckets) {
                val envId = bucket.key
                if (envId.isBlank()) continue
                val gen = shellCache.generation()
                val filter = FfiShellCardCountFilter(environmentId = envId, kind = null, ownedOnly = false)
                val envCounts = shellCache.cardsCounts(gen, CacheReadClass.REQUIRED, filter)
                val envStatus = aggregateBuckets(envCounts.byStatus)
                machines[envId] = toMachineCounts(envId, bucket.count.toLong(), envStatus)
            }
        }
        return NativeShellSummaryRecord(
            totalCards = globalCounts.total.toLong(),
            ownedCards = globalCounts.ownedTotal.toLong(),
            unreadTotal = globalCounts.unreadTotal.toLong(),
            archivedCards = globalStatus.archived,
            totalRunning = globalStatus.running,
            totalNeedsYou = globalStatus.needsYou,
            machines = machines,
        )
    }

    private data class StatusCounts(
        val archived: Long = 0L,
        val running: Long = 0L,
        val needsYou: Long = 0L,
    )

    private fun aggregateBuckets(buckets: List<FfiShellCardBucketCount>): StatusCounts {
        var archived = 0L
        var running = 0L
        var needsYou = 0L
        for (bucket in buckets) {
            val count = bucket.count.toLong()
            when (bucket.key.trim().lowercase()) {
                "archived" -> archived += count
                "running" -> running += count
                "needs_you", "needs_approval", "waiting" -> needsYou += count
            }
        }
        return StatusCounts(archived = archived, running = running, needsYou = needsYou)
    }

    private fun toMachineCounts(envId: String, total: Long, status: StatusCounts): ThreadsShellMachineCounts =
        ThreadsShellMachineCounts(
            machineId = envId,
            totalCards = total.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
            archivedCards = status.archived.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
            runningCards = status.running.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
            needsYouCards = status.needsYou.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
        )

    fun wrapShellCache(shellCache: CacheShellHandle): RustShellCacheBackend = object : RustShellCacheBackend {
        override fun runLegacyImportIfNeeded(
            descriptor: SQLiteCatalogMetadataProvider.LegacyImportDescriptor,
            nowMs: Long,
        ): Boolean {
            val statusGen = shellCache.generation()
            val status = shellCache.legacyImportStatus(statusGen, CacheReadClass.REQUIRED, nowMs)
            if (isCompletedPhase(status.phase)) return true
            val sources = FfiLegacyImportSources(
                hotShellDbPath = descriptor.hotShellDbPath,
                clientDbPath = descriptor.clientDbPath,
                conversationsDbPath = descriptor.conversationsDbPath,
                threadOutboxDir = descriptor.threadOutboxDir,
                appGroupEntries = emptyList(),
            )
            val runGen = shellCache.generation()
            val report = shellCache.legacyImportRun(runGen, sources, nowMs)
            return isCompletedPhase(report.phase)
        }

        override fun readCatalogMetadataKv(nowMs: Long): String? {
            val gen = shellCache.generation()
            val entry = shellCache.kvGet(
                gen,
                CacheReadClass.REQUIRED,
                SQLiteCatalogMetadataProvider.SHELL_STORE_CATALOG_NAMESPACE,
                SQLiteCatalogMetadataProvider.CATALOG_METADATA_KEY,
                nowMs,
            )
            return entry?.value?.takeIf { it.trim().isNotEmpty() }
        }

        private fun isCompletedPhase(phase: FfiMigrationPhase?): Boolean =
            phase == FfiMigrationPhase.COMPLETE || phase == FfiMigrationPhase.IMPORTED_PENDING_CLEANUP
    }

    fun wrapComposerDrafts(composerOutbox: ComposerOutboxHandle): RustComposerDraftsBackend =
        object : RustComposerDraftsBackend {
            override fun listDrafts(): List<NativeComposerDraftRecord> =
                composerOutbox.listDrafts().mapNotNull(::mapDraftState)

            override fun getStickyModelSelection(): ComposerSelection? =
                composerOutbox.getStickyModelSelection()?.let(::mapStickyModelSelection)

            override fun setStickyModelSelection(selection: ComposerSelection?) {
                val ffiSelection = selection?.let { sel ->
                    val provider = sel.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() } ?: "default"
                    val effort = when (LiveGoatCoreClientProjections.normalizeReasoningEffortEnumName(sel.effort)) {
                        "LOW" -> FfiReasoningEffort.LOW
                        "MEDIUM" -> FfiReasoningEffort.MEDIUM
                        "HIGH" -> FfiReasoningEffort.HIGH
                        "MAX" -> FfiReasoningEffort.MAX
                        else -> null
                    }
                    val mode = when (LiveGoatCoreClientProjections.normalizeInteractionModeEnumName(sel.mode)) {
                        "PLAN" -> FfiComposerInteractionMode.PLAN
                        "REVIEW" -> FfiComposerInteractionMode.REVIEW
                        "STEER" -> FfiComposerInteractionMode.STEER
                        else -> FfiComposerInteractionMode.DEFAULT
                    }
                    FfiComposerModelSelection(
                        providerInstanceId = provider,
                        modelId = sel.modelId.trim(),
                        reasoningEffort = effort,
                        interactionMode = mode,
                    )
                }
                composerOutbox.setStickyModelSelection(ffiSelection)
            }

            override fun flushDrafts() {
                composerOutbox.flushDrafts()
            }

            override fun clearDraft(
                environmentId: String,
                scopeId: String,
                preserveModelSelection: Boolean,
                nowMs: Long,
            ) {
                composerOutbox.clearDraft(
                    key = FfiComposerDraftKey(environmentId = environmentId, scopeId = scopeId),
                    preserveModelSelection = preserveModelSelection,
                    nowMs = nowMs.coerceAtLeast(0L).toULong(),
                )
            }
        }

    fun wrapConversationCache(cache: ConversationCache): RustConversationCacheBackend =
        object : RustConversationCacheBackend {
            override fun loadThreadBaseline(
                environmentId: String,
                threadId: String,
                required: Boolean,
            ): NativeThreadBaselineRecord? {
                val gen = cache.generation()
                val readClass = if (required) CacheReadClass.REQUIRED else CacheReadClass.SPECULATIVE
                val raw = cache.loadThreadBaseline(gen, readClass, environmentId, threadId) ?: return null
                return NativeThreadBaselineRecord(
                    scope = raw.scope,
                    baselineSeq = raw.baselineSeq.toLong(),
                    baseline = raw.baseline,
                    deltas = raw.deltas.map { it.seq.toLong() to it.payload },
                    cursorSeq = raw.cursorSeq.toLong(),
                    generation = raw.generation.toLong(),
                )
            }

            override fun saveThreadBaseline(
                environmentId: String,
                threadId: String,
                seq: Long,
                payload: ByteArray,
                essential: Boolean,
            ): Long? {
                if (seq < 0L) return null
                val gen = cache.generation()
                val writeClass = if (essential) CacheWriteClass.ESSENTIAL else CacheWriteClass.OPTIONAL
                val receipt = cache.saveThreadBaseline(
                    generation = gen,
                    kind = writeClass,
                    environmentId = environmentId,
                    threadId = threadId,
                    seq = seq.toULong(),
                    payload = payload,
                )
                return receipt.generation.toLong()
            }
        }

    private fun mapStickyModelSelection(raw: FfiComposerModelSelection): ComposerSelection? {
        val modelId = raw.modelId.trim()
        val providerId = raw.providerInstanceId.trim().takeIf {
            it.isNotEmpty() && !it.equals("default", ignoreCase = true)
        }
        if (modelId.isEmpty() && providerId == null) return null
        return ComposerSelection(
            modelId = modelId,
            modelLabel = modelId,
            providerInstanceId = providerId,
            mode = raw.interactionMode.name.lowercase(),
            effort = raw.reasoningEffort?.name?.lowercase().orEmpty(),
        )
    }

    private fun mapDraftState(raw: FfiComposerDraftState): NativeComposerDraftRecord? {
        val envId = raw.key.environmentId.trim()
        val scopeId = raw.key.scopeId.trim()
        if (envId.isEmpty() || scopeId.isEmpty()) return null
        return NativeComposerDraftRecord(
            environmentId = envId,
            scopeId = scopeId,
            text = raw.text,
            attachmentPaths = raw.attachmentPaths.filter { it.isNotBlank() },
            updatedAtMs = raw.updatedAtMs.toLong(),
            modelSelection = raw.modelSelection?.let(::mapStickyModelSelection),
            replyToMessageId = raw.replyToMessageId,
            editingOutboxEntryId = raw.editingOutboxEntryId,
            editSessionId = raw.editSessionId?.toLong(),
        )
    }
}
