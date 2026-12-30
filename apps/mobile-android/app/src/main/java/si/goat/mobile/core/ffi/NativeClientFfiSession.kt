package si.goat.mobile.core.ffi

import si.goat.mobile.core.rpc.NativeComposerDraftRecord
import si.goat.mobile.core.rpc.NativeThreadBaselineRecord
import si.goat.mobile.core.storage.SQLiteCatalogMetadataProvider
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteRevocationReason
import si.goat.mobile.features.notes.NoteRevokedEnvironmentTombstone
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.threads.ComposerSelection
import java.util.concurrent.Executor

/**
 * Compile-time typed backend seam for Rust `CacheShellHandle` legacy import and KV catalog reads.
 */
interface RustShellCacheBackend {
    fun runLegacyImportIfNeeded(
        descriptor: SQLiteCatalogMetadataProvider.LegacyImportDescriptor,
        nowMs: Long,
    ): Boolean

    fun readCatalogMetadataKv(nowMs: Long): String?
}

/**
 * Compile-time typed backend seam for Rust `ComposerOutboxHandle` v2 drafts and sticky model selection.
 */
internal interface RustComposerDraftsBackend {
    fun listDrafts(): List<NativeComposerDraftRecord>
    fun getStickyModelSelection(): ComposerSelection?
    fun setStickyModelSelection(selection: ComposerSelection?)
    fun flushDrafts()
    fun clearDraft(environmentId: String, scopeId: String, preserveModelSelection: Boolean, nowMs: Long)
}

/**
 * Compile-time typed backend seam for Rust `ConversationCache` thread baseline LRU storage.
 */
internal interface RustConversationCacheBackend {
    fun loadThreadBaseline(environmentId: String, threadId: String, required: Boolean): NativeThreadBaselineRecord?
    fun saveThreadBaseline(
        environmentId: String,
        threadId: String,
        seq: Long,
        payload: ByteArray,
        essential: Boolean,
    ): Long?
}

/**
 * Compile-time typed backend seam for Rust `NotesStoreHandle` durable outbox and environment revocation.
 */
internal interface RustNotesStoreBackend {
    fun listNoteOutbox(environmentId: String?): List<NoteOutboxRow>
    fun enqueueNoteOutbox(
        environmentId: String,
        path: String,
        title: String?,
        body: String,
        status: NoteStatus?,
        tags: List<String>,
        baseRevision: String?,
        nowMs: Long,
    ): NoteOutboxRow
    fun markNoteOutboxInFlight(environmentId: String, path: String): NoteOutboxRow
    fun ackNoteOutbox(
        environmentId: String,
        path: String,
        sentUpdatedAtMs: Long,
        newRevision: String,
    ): NoteOutboxRow?
    fun markNoteOutboxConflict(environmentId: String, path: String, remoteJson: String): NoteOutboxRow
    fun resolveNoteOutboxConflict(
        environmentId: String,
        path: String,
        keepMine: Boolean,
        newBaseRevision: String?,
    ): NoteOutboxRow?
    fun clearNoteOutboxInFlight(environmentId: String, path: String): Boolean = false
    fun removeNoteOutbox(environmentId: String, path: String)
    fun revokeEnvironment(
        environmentId: String,
        reason: NoteRevocationReason,
        nowMs: Long,
    ): NoteRevokedEnvironmentTombstone
    fun reinstateEnvironment(environmentId: String): NoteRevokedEnvironmentTombstone?
    fun isEnvironmentRevoked(environmentId: String): Boolean
    fun rawPreservedTitleAndTags(environmentId: String, path: String): Pair<String?, List<String>> =
        null to emptyList()
    fun close() = Unit
}

/**
 * Compile-time typed session backing [UniFFINativeClientBridge] without any JVM reflection.
 * Implemented directly over `expo.modules.goatpenrs.core.NativeClientHandle` in `src/uniffiDirect`
 * and supplied by pure-Kotlin test doubles in headless JVM unit tests.
 */
internal interface NativeClientFfiSession {
    val rawHandle: Any? get() = null
    val conversationCacheHandle: Any? get() = null
    val shellCacheHandle: Any? get() = null
    val penTransportHandle: Any? get() = null
    val rpcHandle: Any? get() = null
    val composerOutboxHandle: Any? get() = null
    val notesHandle: Any? get() = null
    val cardIndexesHandle: Any? get() = null
    val threadSessionHandle: Any? get() = null

    val shellCacheBackend: RustShellCacheBackend? get() = null
    val composerDraftsBackend: RustComposerDraftsBackend? get() = null
    val conversationCacheBackend: RustConversationCacheBackend? get() = null

    fun openNotesStoreBackend(forceShellReopen: Boolean): Pair<RustNotesStoreBackend, Boolean>? = null

    fun subscribeWake(callbackExecutor: Executor, onWake: (revision: Long, pendingChanges: Long) -> Unit): Long
    fun unsubscribeWake(subscriptionId: Long): Boolean
    fun drainChanges(byteBudget: Long): NativeChangeBatch
    fun setActiveSurface(surface: NativeClientSurface, nowMs: Long)
    fun activeMarkdownText(): String?
    fun activeMarkdownTextForThread(environmentId: String, threadId: String): String?
    fun shellSummary(): NativeShellSummaryRecord?

    fun openPenSocket(
        environmentId: String,
        options: PenOpenSocketRequest,
        dispatcher: UniFFIPenSocketProxy.Dispatcher,
        nowMs: Long,
    )
    fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long
    fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    )
    fun closePenSocket(socketId: String, code: Int, reason: String)
    fun clearHostRevocation(environmentId: String): Boolean = false
    fun nextOutboxRetryDeadlineMs(environmentId: String): Long? = null

    fun sendRpcRequest(
        environmentId: String,
        method: String,
        paramsJson: String,
        socketId: String,
        attachmentEpoch: Long,
        clientRequestId: String?,
        timeoutMs: Long?,
        sendViaPen: Boolean,
        nowMs: Long,
    ): NativeRpcOutboundFrame
    fun cancelRpcRequest(requestId: String): Boolean
    fun subscribeStream(
        compactScopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        topic: String,
        paramsJson: String?,
        cursor: String?,
        sendViaPen: Boolean,
    ): NativeRpcOutboundFrame
    fun unsubscribeStream(socketId: String, subscriptionId: String, sendViaPen: Boolean): NativeRpcOutboundFrame?
    fun sendRawTextFrame(socketId: String, payloadJson: String)
    fun ingestRawFrame(environmentId: String, socketId: String, attachmentEpoch: Long, rawJson: String, nowMs: Long)

    // PenPairingService
    fun compiledRelays(): List<String>
    fun newPenIdentity(): PenPhoneIdentityRecord
    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord
    fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord
    fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long): PenPairingHttpResponse
    fun pairClose(pairingId: String)
    fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String, timeoutMs: Long): String
    fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String, timeoutMs: Long): String
    fun requestAccountPhoneAdmit(dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String): String
    fun fetchAccountRoomKey(dial: PenPairingDialRequest): String =
        throw UnsupportedOperationException("PenPairingService.fetchAccountRoomKey unavailable")
    fun pairReadFirstFrame(dial: PenPairingDialRequest, wsPath: String, timeoutMs: Long): String =
        throw UnsupportedOperationException("PenPairingService.pairReadFirstFrame unavailable")
    fun registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: Long,
    ): Boolean
    fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long,
    )

    // ComposerOutboxHandle
    fun enqueueOutboxMessage(
        entryId: String,
        clientRequestId: String,
        environmentId: String,
        threadId: String,
        payloadJson: String,
        nowMs: Long,
        kind: NativeOutboxKind,
    ): Boolean
    fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int): List<NativeOutboxEntryRecord>
    fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long): List<NativeOutboxEntryRecord>
    fun ackOutboxDelivered(clientRequestId: String, nowMs: Long)
    fun recordOutboxFailure(clientRequestId: String, socketGeneration: Long, error: String, permanent: Boolean, nowMs: Long)
    fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean
    fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean
    fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord>

    // Cache, Activity, Lifecycle & Metrics
    fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord>
    fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord>
    fun clearVolatileCache()
    fun willResignActive(nowMs: Long): NativeLifecycleReport
    fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport
    fun didEnterBackground(nowMs: Long): NativeQuiesceReport
    fun backgroundTimeExpiring(nowMs: Long): NativeQuiesceReport
    fun resumeWrites(nowMs: Long): NativeLifecycleReport
    fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport
    fun shutdown(nowMs: Long): NativeQuiesceReport
    fun ffiMetrics(): FfiBoundaryMetricsSnapshot

    // Wave 18-A: Managed sockets (GSB1/inline ping), SQLite v3 root cards, shell summary, card sync cursors
    fun openManagedSocketWithOptions(
        environmentId: String,
        options: PenOpenSocketRequest,
        managedOptions: RustManagedSocketOptions,
        listener: RustManagedSocketListener?,
        nowMs: Long,
    ): Boolean = false
    fun sendManagedText(socketId: String, text: String): Boolean = false
    fun managedSocketInfo(socketId: String): RustManagedSocketInfo? = null
    fun queryRootCardsPage(query: RustRootCardsPageQuery): RustShellCardsPage? = null
    fun shellSummaryCounts(): RustShellSummaryCounts? = null
    fun hydrateCardIndexes(): Long? = null
    fun getCardSyncCursor(environmentId: String): String? = null
    fun setCardSyncCursor(environmentId: String, cursor: String): Boolean = false
    fun clearCardSyncCursor(environmentId: String): Boolean = false
}
