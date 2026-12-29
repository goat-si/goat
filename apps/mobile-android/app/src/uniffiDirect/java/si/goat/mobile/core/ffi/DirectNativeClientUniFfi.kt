package si.goat.mobile.core.ffi

import android.os.Build
import expo.modules.goatpenrs.core.CacheReadClass
import expo.modules.goatpenrs.core.CacheShellHandle
import expo.modules.goatpenrs.core.CacheWriteClass
import expo.modules.goatpenrs.core.FfiActivityFilter
import expo.modules.goatpenrs.core.FfiActivityTab
import expo.modules.goatpenrs.core.FfiOutboxEnqueueRequest
import expo.modules.goatpenrs.core.FfiOutboxEntryKind
import expo.modules.goatpenrs.core.FfiRpcRequestSpec
import expo.modules.goatpenrs.core.FfiShellCardPageQuery
import expo.modules.goatpenrs.core.FfiStreamTopic
import expo.modules.goatpenrs.core.NativeClientHandle
import expo.modules.goatpenrs.core.PenChannel as FfiPenChannel
import expo.modules.goatpenrs.core.PenOpenOptions
import expo.modules.goatpenrs.core.PenPairingService
import expo.modules.goatpenrs.core.PenServiceDial
import expo.modules.goatpenrs.core.defaultNativeClientConfig
import expo.modules.goatpenrs.core.defaultPenPairingConfig
import expo.modules.goatpenrs.core.penPairingIdentityFromNoiseKey
import expo.modules.goatpenrs.core.penPairingNewIdentity
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.OutboxReadMemory
import si.goat.mobile.core.transport.PenChannel
import java.util.concurrent.Executor

/**
 * Direct compile-time UniFFI entry point (zero reflection, 100% R8-safe) constructing and driving
 * `expo.modules.goatpenrs.core.NativeClientHandle` and `PenPairingService`.
 */
internal object DirectNativeClientUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun isAvailable(fingerprint: String? = Build.FINGERPRINT): Boolean =
        !fingerprint.equals("robolectric", ignoreCase = true)

    fun availabilityDiagnostic(fingerprint: String? = Build.FINGERPRINT): String =
        if (fingerprint.equals("robolectric", ignoreCase = true)) {
            "robolectric_jvm_fingerprint"
        } else {
            "available"
        }

    fun wrapShellCache(rawHandle: Any?): RustShellCacheBackend? = when (rawHandle) {
        is RustShellCacheBackend -> rawHandle
        is CacheShellHandle -> DirectNativeClientMappers.wrapShellCache(rawHandle)
        else -> null
    }

    fun defaultManagedSocketOptions(): RustManagedSocketOptions? =
        DirectNativeClientWave18Helpers.defaultManagedSocketOptions()

    fun defaultRootCardsPageQuery(): RustRootCardsPageQuery? =
        DirectNativeClientWave18Helpers.defaultRootCardsPageQuery()

    fun openSession(
        conversationsDbPath: String,
        shellStorePath: String?,
        penChannel: PenChannel,
        directHintsPath: String?,
    ): NativeClientFfiSession {
        val ffiChannel = if (penChannel == PenChannel.DEV) FfiPenChannel.DEV else FfiPenChannel.RELEASE
        val baseConfig = defaultNativeClientConfig(conversationsDbPath)
        val minCap = UniFFINativeClientBridge.MIN_PEN_SOCKET_CAP.toUInt()
        val updatedPen = baseConfig.penTransport.copy(
            channel = ffiChannel,
            maxActiveSockets = maxOf(baseConfig.penTransport.maxActiveSockets, minCap),
            maxPendingOpens = maxOf(baseConfig.penTransport.maxPendingOpens, minCap),
            directHintsPath = directHintsPath ?: baseConfig.penTransport.directHintsPath,
        )
        val config = baseConfig.copy(
            shellStorePath = shellStorePath ?: baseConfig.shellStorePath,
            penTransport = updatedPen,
            directHintsPath = directHintsPath ?: baseConfig.directHintsPath,
        )
        val handle = NativeClientHandle(config)
        val pairingService = runCatching {
            val pairCfg = defaultPenPairingConfig().copy(channel = ffiChannel)
            PenPairingService(pairCfg)
        }.getOrNull()
        runCatching {
            handle.composerOutbox().setMigrationCleanupComplete(true)
        }
        // Before the first dispatch, on every start: a message nobody confirmed waits for Check, Resend or Discard.
        runCatching { handle.composerOutbox().setHoldUncertainOutboxMessages(true) }
            .onFailure { GoatCoreLog.w("Unconfirmed messages are sent again by themselves: ${it.javaClass.simpleName}") }
        return DirectNativeClientFfiSession(handle = handle, pairingService = pairingService)
    }

    private class DirectNativeClientFfiSession(
        private val handle: NativeClientHandle,
        private val pairingService: PenPairingService?,
    ) : NativeClientFfiSession {

        private val conversationCache by lazy { handle.conversationCache() }
        private val shellCache by lazy { handle.shellCache() }
        private val penTransport by lazy { handle.penTransport() }
        private val rpc by lazy { handle.rpc() }
        private val composerOutbox by lazy { handle.composerOutbox() }
        private val outboxMemory = OutboxReadMemory()
        private val notesStore by lazy { handle.notes() }
        private val cardIndexes by lazy { handle.cardIndexes() }
        private val threadSession by lazy { handle.threadSession() }

        override val rawHandle: Any get() = handle
        override val conversationCacheHandle: Any get() = conversationCache
        override val shellCacheHandle: Any get() = shellCache
        override val penTransportHandle: Any get() = penTransport
        override val rpcHandle: Any get() = rpc
        override val composerOutboxHandle: Any get() = composerOutbox
        override val notesHandle: Any get() = notesStore
        override val cardIndexesHandle: Any get() = cardIndexes
        override val threadSessionHandle: Any get() = threadSession

        override val shellCacheBackend: RustShellCacheBackend by lazy {
            DirectNativeClientMappers.wrapShellCache(shellCache)
        }
        override val composerDraftsBackend: RustComposerDraftsBackend by lazy {
            DirectNativeClientMappers.wrapComposerDrafts(composerOutbox)
        }
        override val conversationCacheBackend: RustConversationCacheBackend by lazy {
            DirectNativeClientMappers.wrapConversationCache(conversationCache)
        }

        override fun openNotesStoreBackend(forceShellReopen: Boolean): Pair<RustNotesStoreBackend, Boolean> {
            val fromShell = DirectNotesOutboxUniFfi.openWithShellCache(shellCache)
            return fromShell to true
        }

        private fun requirePairing(): PenPairingService =
            pairingService ?: error("PenPairingService unavailable")

        private fun buildDial(dial: PenPairingDialRequest): PenServiceDial = PenServiceDial(
            nodeId = dial.nodeId,
            remoteNoisePubB64 = dial.remoteNoisePubB64,
            localNoiseKeyB64 = dial.localNoiseKeyB64,
            relays = dial.relays,
            direct = dial.direct,
            service = dial.service,
            timeoutMs = dial.timeoutMs.coerceAtLeast(0L).toULong(),
        )

        override fun subscribeWake(
            callbackExecutor: Executor,
            onWake: (revision: Long, pendingChanges: Long) -> Unit,
        ): Long = DirectNativeClientListenersUniFfi.subscribeWake(handle, callbackExecutor, onWake) ?: 0L

        override fun unsubscribeWake(subscriptionId: Long): Boolean =
            handle.unsubscribeWake(subscriptionId.coerceAtLeast(0L).toULong())

        override fun drainChanges(byteBudget: Long): NativeChangeBatch {
            val raw = handle.drainChanges(byteBudget.coerceAtLeast(0L).toULong())
            return NativeChangeBatch(
                revision = raw.revision.toLong(),
                changes = raw.changes.map(DirectNativeClientMappers::mapClientChange),
                hasMore = raw.hasMore,
                approxBytes = raw.approxBytes.toLong(),
            )
        }

        override fun setActiveSurface(surface: NativeClientSurface, nowMs: Long) {
            handle.setActiveSurface(
                DirectNativeClientMappers.toFfiSurface(surface),
                nowMs.coerceAtLeast(0L).toULong(),
            )
        }

        override fun activeMarkdownText(): String? =
            DirectNativeClientMappers.extractMarkdownText(handle.activeMarkdownSnapshot())

        override fun activeMarkdownTextForThread(environmentId: String, threadId: String): String? =
            DirectNativeClientMappers.extractMarkdownText(
                handle.activeMarkdownSnapshotForThread(environmentId, threadId),
            )

        override fun shellSummary(): NativeShellSummaryRecord? = runCatching {
            DirectNativeClientMappers.buildShellSummary(handle.shellCardsSummary(), shellCache)
        }.getOrNull()

        override fun openPenSocket(
            environmentId: String,
            options: PenOpenSocketRequest,
            dispatcher: UniFFIPenSocketProxy.Dispatcher,
            nowMs: Long,
        ) {
            if (DirectNativeClientListenersUniFfi.openPenSocket(penTransport, options, dispatcher)) {
                GoatCoreLog.i("Opening Pen socket via direct PenTransportManager env=$environmentId socketId=${options.socketId} nodeId=${options.nodeId}")
                return
            }
            val ffiOpts = PenOpenOptions(
                socketId = options.socketId,
                generation = options.generation.coerceAtLeast(0L).toULong(),
                nodeId = options.nodeId,
                remoteNoisePubB64 = options.remoteNoisePubB64,
                localNoiseKeyB64 = options.localNoiseKeyB64,
                localSignKeyB64 = options.localSignKeyB64,
                relays = options.relays,
                fallbackRelays = options.fallbackRelays,
                direct = options.direct,
                service = options.service,
                wsPath = options.wsPath,
                timeoutMs = options.timeoutMs.coerceAtLeast(0L).toULong(),
            )
            handle.openManagedSocket(environmentId, ffiOpts, nowMs.coerceAtLeast(0L).toULong())
        }

        override fun attachSocket(environmentId: String, socketId: String, nowMs: Long): Long =
            handle.attachSocket(environmentId, socketId, nowMs.coerceAtLeast(0L).toULong()).attachmentEpoch.toLong()

        override fun onSocketClosed(
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
            closeCode: Int?,
            reason: String,
            nowMs: Long,
        ) {
            handle.onSocketClosed(
                environmentId = environmentId,
                socketId = socketId,
                attachmentEpoch = attachmentEpoch.coerceAtLeast(0L).toULong(),
                closeCode = closeCode?.coerceIn(0, UShort.MAX_VALUE.toInt())?.toUShort(),
                reason = reason,
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
        }

        override fun closePenSocket(socketId: String, code: Int, reason: String) {
            runCatching {
                penTransport.closeSocket(socketId, code.coerceIn(0, UShort.MAX_VALUE.toInt()).toUShort(), reason)
            }
        }

        override fun clearHostRevocation(environmentId: String): Boolean =
            runCatching { rpc.clearRevocation(environmentId) }.getOrDefault(false)

        override fun nextOutboxRetryDeadlineMs(environmentId: String): Long? =
            runCatching { composerOutbox.nextRetryDeadlineMs(environmentId)?.toLong() }.getOrNull()

        override fun sendRpcRequest(
            environmentId: String,
            method: String,
            paramsJson: String,
            socketId: String,
            attachmentEpoch: Long,
            clientRequestId: String?,
            timeoutMs: Long?,
            sendViaPen: Boolean,
            nowMs: Long,
        ): NativeRpcOutboundFrame {
            val spec = FfiRpcRequestSpec(
                environmentId = environmentId,
                method = method,
                paramsJson = paramsJson,
                timeoutMs = timeoutMs?.coerceAtLeast(0L)?.toULong(),
            )
            val raw = handle.sendRpcRequest(
                spec = spec,
                socketId = socketId,
                attachmentEpoch = attachmentEpoch.coerceAtLeast(0L).toULong(),
                clientRequestId = clientRequestId,
                sendViaPen = sendViaPen,
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
            return DirectNativeClientMappers.mapOutboundFrame(raw)
        }

        override fun cancelRpcRequest(requestId: String): Boolean =
            runCatching { handle.cancelRpcRequest(requestId) }.getOrDefault(false)

        override fun subscribeStream(
            compactScopeId: String,
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
            topic: String,
            paramsJson: String?,
            cursor: String?,
            sendViaPen: Boolean,
        ): NativeRpcOutboundFrame {
            val ffiTopic = FfiStreamTopic(environmentId = environmentId, topic = topic, cursor = cursor)
            val raw = rpc.subscribe(
                scopeId = compactScopeId,
                socketId = socketId,
                attachmentEpoch = attachmentEpoch.coerceAtLeast(0L).toULong(),
                topic = ffiTopic,
                paramsJson = paramsJson,
            )
            val outbound = DirectNativeClientMappers.mapOutboundFrame(raw)
            if (sendViaPen) penTransport.sendText(socketId, outbound.payloadJson)
            return outbound
        }

        override fun unsubscribeStream(
            socketId: String,
            subscriptionId: String,
            sendViaPen: Boolean,
        ): NativeRpcOutboundFrame? {
            val raw = rpc.unsubscribe(subscriptionId) ?: return null
            val outbound = DirectNativeClientMappers.mapOutboundFrame(raw)
            if (sendViaPen) penTransport.sendText(outbound.socketId.ifBlank { socketId }, outbound.payloadJson)
            return outbound
        }

        override fun sendRawTextFrame(socketId: String, payloadJson: String) {
            penTransport.sendText(socketId, payloadJson)
        }

        override fun ingestRawFrame(
            environmentId: String,
            socketId: String,
            attachmentEpoch: Long,
            rawJson: String,
            nowMs: Long,
        ) {
            handle.ingestRawFrame(
                environmentId = environmentId,
                socketId = socketId,
                attachmentEpoch = attachmentEpoch.coerceAtLeast(0L).toULong(),
                rawJson = rawJson,
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
        }

        // ---- PenPairingService ----

        override fun compiledRelays(): List<String> =
            pairingService?.compiledRelays()?.takeIf { it.isNotEmpty() } ?: PenChannel.DEFAULT_RELEASE_RELAYS

        override fun newPenIdentity(): PenPhoneIdentityRecord {
            val raw = penPairingNewIdentity()
            return PenPhoneIdentityRecord(
                nodeId = raw.nodeId,
                noisePubB64 = raw.noisePubB64,
                signPubB64 = raw.signPubB64,
                noiseKeyB64 = raw.noiseKeyB64.orEmpty(),
            )
        }

        override fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord {
            val raw = penPairingIdentityFromNoiseKey(noiseKeyB64)
            return PenPhoneIdentityRecord(
                nodeId = raw.nodeId,
                noisePubB64 = raw.noisePubB64,
                signPubB64 = raw.signPubB64,
                noiseKeyB64 = noiseKeyB64,
            )
        }

        override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord {
            val opened = requirePairing().pairOpen(buildDial(dial), inviteSecretB64)
            return PenPairingOpenedRecord(
                pairingId = opened.pairingId,
                code = opened.code,
                sasB64 = opened.sasB64,
                handshakeHashB64 = opened.handshakeHashB64,
            )
        }

        override fun pairRequest(
            pairingId: String,
            method: String,
            path: String,
            body: String,
            timeoutMs: Long,
        ): PenPairingHttpResponse {
            val resp = requirePairing().pairRequest(
                pairingId = pairingId,
                method = method,
                path = path,
                body = body,
                timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
            )
            return PenPairingHttpResponse(status = resp.status.toInt(), body = resp.body)
        }

        override fun pairClose(pairingId: String) {
            pairingService?.let { svc -> runCatching { svc.pairClose(pairingId) } }
        }

        override fun startDeviceLogin(
            noiseKeyB64: String,
            loginUrl: String,
            provider: String,
            deviceName: String,
            timeoutMs: Long,
        ): String = requirePairing().startDeviceLogin(
            noiseKeyB64 = noiseKeyB64,
            loginUrl = loginUrl,
            provider = provider,
            deviceName = deviceName,
            timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
        )

        override fun pollDeviceToken(
            noiseKeyB64: String,
            loginUrl: String,
            deviceCode: String,
            timeoutMs: Long,
        ): String = requirePairing().pollDeviceToken(
            noiseKeyB64 = noiseKeyB64,
            loginUrl = loginUrl,
            deviceCode = deviceCode,
            timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
        )

        override fun requestAccountPhoneAdmit(
            dial: PenPairingDialRequest,
            assertionJson: String,
            deviceName: String,
            platform: String,
        ): String = requirePairing().requestAccountPhoneAdmit(
            dial = buildDial(dial),
            assertionJson = assertionJson,
            deviceName = deviceName,
            platform = platform,
        )

        override fun fetchAccountRoomKey(dial: PenPairingDialRequest): String =
            requirePairing().fetchAccountRoomKey(buildDial(dial))

        override fun pairReadFirstFrame(dial: PenPairingDialRequest, wsPath: String, timeoutMs: Long): String =
            requirePairing().pairReadFirstFrame(buildDial(dial), wsPath, timeoutMs.coerceAtLeast(0L).toULong())

        override fun registerPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            platform: String,
            pushToken: String,
            environment: String,
            entitlement: String,
            timeoutMs: Long,
        ): Boolean = requirePairing().registerPushDevice(
            noiseKeyB64 = noiseKeyB64,
            baseUrl = baseUrl,
            accountId = accountId,
            deviceId = deviceId,
            platform = platform,
            pushToken = pushToken,
            environment = environment,
            entitlement = entitlement,
            timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
        ).registered

        override fun unregisterPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            entitlement: String,
            timeoutMs: Long,
        ) {
            requirePairing().unregisterPushDevice(
                noiseKeyB64 = noiseKeyB64,
                baseUrl = baseUrl,
                accountId = accountId,
                deviceId = deviceId,
                entitlement = entitlement,
                timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
            )
        }

        // ---- ComposerOutboxHandle ----

        override fun enqueueOutboxMessage(
            entryId: String,
            clientRequestId: String,
            environmentId: String,
            threadId: String,
            payloadJson: String,
            nowMs: Long,
            kind: NativeOutboxKind,
        ): Boolean {
            val ffiKind = when (kind) {
                NativeOutboxKind.THREAD_MESSAGE -> FfiOutboxEntryKind.THREAD_MESSAGE
                NativeOutboxKind.OFFLINE_APPROVAL -> FfiOutboxEntryKind.OFFLINE_APPROVAL
            }
            val request = FfiOutboxEnqueueRequest(
                entryId = entryId,
                clientRequestId = clientRequestId,
                environmentId = environmentId,
                scopeId = threadId,
                kind = ffiKind,
                payloadJson = payloadJson,
                attachmentPaths = emptyList(),
                tombstoneEpoch = null,
            )
            composerOutbox.enqueueOutboxEntry(request, nowMs.coerceAtLeast(0L).toULong())
            return true
        }

        override fun takeReadyOutboxEntries(
            environmentId: String,
            socketGeneration: Long,
            nowMs: Long,
            maxEntries: Int,
        ): List<NativeOutboxEntryRecord> = composerOutbox.takeReadyForDispatch(
            environmentId = environmentId,
            socketGeneration = socketGeneration.coerceAtLeast(0L).toULong(),
            nowMs = nowMs.coerceAtLeast(0L).toULong(),
            maxEntries = maxEntries.coerceAtLeast(0).toUInt(),
        ).map(DirectNativeClientMappers::mapOutboxEntry)

        override fun onOutboxSocketReconnected(
            environmentId: String,
            newSocketGeneration: Long,
            nowMs: Long,
        ): List<NativeOutboxEntryRecord> = composerOutbox.onSocketReconnected(
            environmentId = environmentId,
            newSocketGeneration = newSocketGeneration.coerceAtLeast(0L).toULong(),
            nowMs = nowMs.coerceAtLeast(0L).toULong(),
        ).map(DirectNativeClientMappers::mapOutboxEntry)

        override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) {
            runCatching { composerOutbox.ackDelivered(clientRequestId, nowMs.coerceAtLeast(0L).toULong()) }
                .onSuccess { outboxMemory.forget { it.clientRequestId == clientRequestId } }
        }

        override fun recordOutboxFailure(
            clientRequestId: String,
            socketGeneration: Long,
            error: String,
            permanent: Boolean,
            nowMs: Long,
        ) {
            val gen = socketGeneration.coerceAtLeast(0L).toULong()
            val ts = nowMs.coerceAtLeast(0L).toULong()
            runCatching {
                if (permanent) {
                    composerOutbox.recordPermanentFailure(clientRequestId, gen, error, ts)
                } else {
                    composerOutbox.recordTransientFailure(clientRequestId, gen, error, ts)
                }
            }
        }

        override fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean =
            runCatching {
                composerOutbox.retryFailedOutboxEntry(entryId, nowMs.coerceAtLeast(0L).toULong())
                true
            }.recoverCatching {
                // A held message has not failed, so only its own Resend lets it go. The host drops a repeat by its request id.
                composerOutbox.resendUncertainOutboxEntry(entryId, nowMs.coerceAtLeast(0L).toULong())
                true
            }.getOrDefault(false)

        override fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean =
            runCatching {
                composerOutbox.cancelOutboxEntry(entryId, nowMs.coerceAtLeast(0L).toULong())
                outboxMemory.forget { it.entryId == entryId }
                true
            }.getOrDefault(false)

        override fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord> =
            outboxMemory.read(environmentId) {
                composerOutbox.listOutboxEntries(environmentId, null).mapNotNull(DirectNativeClientMappers::mapWaitingOutboxEntry)
            }

        // ---- Cache, Activity, Lifecycle & Metrics ----

        override fun queryShellCards(environmentId: String?, limit: Int): List<NativeShellCardRecord> = runCatching {
            val gen = shellCache.generation()
            val query = FfiShellCardPageQuery(
                environmentId = environmentId,
                kind = "thread",
                status = null,
                ownedOnly = false,
                cursor = null,
                limit = limit.coerceAtLeast(0).toUInt(),
            )
            shellCache.cardsQueryPage(gen, CacheReadClass.REQUIRED, query).items.map { card ->
                NativeShellCardRecord(
                    environmentId = card.environmentId,
                    threadId = card.threadId,
                    title = card.title,
                    subtitle = card.subtitle,
                    projectId = card.projectId.ifBlank { "default" },
                    status = card.status.ifBlank { "ready" },
                    owned = card.owned,
                    unreadCount = card.unreadCount.toInt(),
                    sortTsMs = card.sortTsMs,
                )
            }
        }.getOrDefault(emptyList())

        override fun listActivityItems(nowMs: Long): List<NativeActivityItemRecord> = runCatching {
            val filter = FfiActivityFilter(
                tab = FfiActivityTab.ALL,
                ownedAgentsOnly = false,
                includeSnoozed = true,
                includeSettled = false,
                includeArchived = false,
                environmentId = null,
            )
            threadSession.listActivityItems(filter, nowMs.coerceAtLeast(0L).toULong())
                .map(DirectNativeClientMappers::mapActivityItem)
        }.getOrDefault(emptyList())

        override fun clearVolatileCache() {
            runCatching {
                val gen = shellCache.generation()
                shellCache.kvClearVolatile(gen, CacheWriteClass.OPTIONAL)
            }
        }

        override fun willResignActive(nowMs: Long): NativeLifecycleReport =
            DirectNativeClientMappers.mapLifecycleReport(
                handle.willResignActive(nowMs.coerceAtLeast(0L).toULong()),
            )

        override fun quiesceAndClose(deadlineMs: Long, nowMs: Long): NativeQuiesceReport {
            val ts = nowMs.coerceAtLeast(0L).toULong()
            val raw = if (deadlineMs <= 0L) {
                handle.backgroundTimeExpiring(ts)
            } else {
                handle.quiesceAndClose(deadlineMs.toULong(), ts)
            }
            return DirectNativeClientMappers.mapQuiesceReport(raw)
        }

        override fun didEnterBackground(nowMs: Long): NativeQuiesceReport =
            DirectNativeClientMappers.mapQuiesceReport(
                handle.didEnterBackground(nowMs.coerceAtLeast(0L).toULong()),
            )

        override fun backgroundTimeExpiring(nowMs: Long): NativeQuiesceReport =
            DirectNativeClientMappers.mapQuiesceReport(
                handle.backgroundTimeExpiring(nowMs.coerceAtLeast(0L).toULong()),
            )

        override fun resumeWrites(nowMs: Long): NativeLifecycleReport =
            DirectNativeClientMappers.mapLifecycleReport(
                handle.resumeWrites(nowMs.coerceAtLeast(0L).toULong()),
            )

        override fun trimMemory(keepActiveSurface: Boolean): NativeTrimReport {
            val raw = handle.trimMemory(keepActiveSurface)
            return NativeTrimReport(
                engineScopes = raw.engineScopes.toLong(),
                evictedSessions = raw.evictedSessions.toInt(),
                evictedMarkdownSessions = raw.evictedMarkdownSessions.toInt(),
                conversationsTrimmed = raw.conversationsTrimmed,
            )
        }

        override fun shutdown(nowMs: Long): NativeQuiesceReport {
            runCatching { pairingService?.shutdown() }
            return DirectNativeClientMappers.mapQuiesceReport(
                handle.shutdown(nowMs.coerceAtLeast(0L).toULong()),
            )
        }

        override fun ffiMetrics(): FfiBoundaryMetricsSnapshot {
            val raw = handle.ffiMetrics()
            return FfiBoundaryMetricsSnapshot(
                rustInternalEventsTotal = raw.rustInternalEventsTotal.toLong(),
                ffiCallsTotal = raw.ffiCallsTotal.toLong(),
                ffiBytesOutTotal = raw.ffiBytesOutTotal.toLong(),
                wakeSignalsTotal = raw.wakeSignalsTotal.toLong(),
                coalescedBatchesTotal = raw.coalescedBatchesTotal.toLong(),
                offscreenSuppressedEventsTotal = raw.offscreenSuppressedEventsTotal.toLong(),
            )
        }

        // ---- Wave 18-A: Managed sockets (GSB1/inline ping), SQLite v3 root cards, cursors ----

        override fun openManagedSocketWithOptions(
            environmentId: String,
            options: PenOpenSocketRequest,
            managedOptions: RustManagedSocketOptions,
            listener: RustManagedSocketListener?,
            nowMs: Long,
        ): Boolean {
            DirectNativeClientWave18Helpers.openManagedSocketWithOptions(
                handle = handle,
                environmentId = environmentId,
                options = options,
                managedOptions = managedOptions,
                listener = listener,
                nowMs = nowMs,
            )
            return true
        }

        override fun sendManagedText(socketId: String, text: String): Boolean {
            handle.sendText(socketId, text)
            return true
        }

        override fun managedSocketInfo(socketId: String): RustManagedSocketInfo? =
            runCatching { handle.managedSocketInfo(socketId)?.let(DirectNativeClientWave18Helpers::mapManagedSocketInfo) }
                .getOrNull()

        override fun queryRootCardsPage(query: RustRootCardsPageQuery): RustShellCardsPage? =
            runCatching {
                val ffiQuery = DirectNativeClientWave18Helpers.toFfiRootCardsQuery(query)
                DirectNativeClientWave18Helpers.mapCardsPage(handle.queryRootCardsPage(ffiQuery))
            }.getOrNull()

        override fun shellSummaryCounts(): RustShellSummaryCounts? =
            runCatching { DirectNativeClientWave18Helpers.mapShellSummary(handle.shellSummaryCounts()) }.getOrNull()

        override fun hydrateCardIndexes(): Long? =
            runCatching { handle.hydrateCardIndexes().toLong() }.getOrNull()

        override fun getCardSyncCursor(environmentId: String): String? =
            runCatching { handle.getCardSyncCursor(environmentId) }.getOrNull()

        override fun setCardSyncCursor(environmentId: String, cursor: String): Boolean =
            runCatching {
                handle.setCardSyncCursor(environmentId, cursor)
                true
            }.getOrDefault(false)

        override fun clearCardSyncCursor(environmentId: String): Boolean =
            runCatching {
                handle.clearCardSyncCursor(environmentId)
                true
            }.getOrDefault(false)
    }
}
