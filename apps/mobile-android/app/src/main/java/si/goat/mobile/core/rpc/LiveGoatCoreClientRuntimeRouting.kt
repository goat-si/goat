package si.goat.mobile.core.rpc

import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.ThreadReplayGapFiller
import si.goat.mobile.features.threads.detail.ThreadLinkClock
import si.goat.mobile.features.threads.detail.ThreadLoadProblem
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.newtask.newTaskHostPhase

/**
 * Cohesive fleet routing, card pagination, thread LRU/subscription/presence, and foreground zombie
 * probe operations backing [LiveGoatCoreClientRuntime] member delegates.
 */
internal object LiveGoatCoreClientRuntimeRouting {

    fun resolveRouteTarget(
        rt: LiveGoatCoreClientRuntime,
        environmentId: String?,
    ): LiveGoatCoreClientRuntime.ResolvedRouteTarget? {
        val target = environmentId?.trim().orEmpty()
        if (target.isEmpty()) {
            val attached = rt.resolveAttachedSocket(null) ?: return null
            return LiveGoatCoreClientRuntime.ResolvedRouteTarget(attached.environmentId, null)
        }
        if (rt.attachedSockets.containsKey(target) || rt.hostLookup(target) != null) {
            return LiveGoatCoreClientRuntime.ResolvedRouteTarget(target, null)
        }
        val peer = rt.frames.fleetState.relayHubForMachine(target)
        if (peer != null) {
            return LiveGoatCoreClientRuntime.ResolvedRouteTarget(peer.hubEnvironmentId, peer.nodeId to peer.name)
        }
        val cardHub = rt.frames.remoteCardHub(target)
        if (cardHub != null) {
            return LiveGoatCoreClientRuntime.ResolvedRouteTarget(cardHub.first, target to cardHub.second)
        }
        return null
    }

    fun resolveTransportAndMachine(
        rt: LiveGoatCoreClientRuntime,
        targetEnvironmentId: String?,
        remoteMachineNodeId: String? = null,
        remoteMachineName: String? = null,
    ): Pair<String?, JSONObject?> {
        if (!remoteMachineNodeId.isNullOrBlank()) {
            // P1-1: If the canonical target machine has an attached direct socket, route directly
            // without a relay hop or `machine` ref.
            if (rt.attachedSockets.containsKey(remoteMachineNodeId)) {
                return remoteMachineNodeId to null
            }
            val wireNodeId = rt.frames.remoteCardWireNodeId(remoteMachineNodeId)
                ?: remoteMachineNodeId
            val transport = targetEnvironmentId?.takeIf { rt.attachedSockets.containsKey(it) }
                ?: rt.frames.fleetState.allMachines()
                    .firstOrNull {
                        (it.nodeId == wireNodeId || it.nodeId == remoteMachineNodeId) &&
                            rt.attachedSockets.containsKey(it.hubEnvironmentId)
                    }
                    ?.hubEnvironmentId
                ?: rt.frames.remoteCardHub(remoteMachineNodeId)?.first?.takeIf { rt.attachedSockets.containsKey(it) }
                ?: rt.frames.remoteCardHub(wireNodeId)?.first?.takeIf { rt.attachedSockets.containsKey(it) }
                ?: rt.activeEnvironmentId
            val ref = machineRefJson(rt, wireNodeId).apply {
                remoteMachineName?.trim()?.takeIf { it.isNotEmpty() }?.let { put("name", it) }
            }
            return transport to ref
        }
        val target = targetEnvironmentId?.takeIf { it.isNotBlank() } ?: return rt.activeEnvironmentId to null
        if (rt.attachedSockets.containsKey(target)) return target to null
        val peer = rt.frames.fleetState.allMachines().firstOrNull { !it.isLocalHub && it.nodeId == target }
        if (peer != null && rt.attachedSockets.containsKey(peer.hubEnvironmentId)) {
            val ref = machineRefJson(rt, peer.nodeId).put("name", peer.name)
            return peer.hubEnvironmentId to ref
        }
        val cardHub = rt.frames.remoteCardHub(target)
        if (cardHub != null && rt.attachedSockets.containsKey(cardHub.first)) {
            val wireId = rt.frames.remoteCardWireNodeId(target) ?: target
            val ref = machineRefJson(rt, wireId).put("name", cardHub.second)
            return cardHub.first to ref
        }
        return target to null
    }

    fun probeConnectedSocketsOnForeground(
        rt: LiveGoatCoreClientRuntime,
        probeTimeoutMs: Long = LiveGoatCoreClientRuntime.DEFAULT_ZOMBIE_PROBE_TIMEOUT_MS,
    ) {
        if (!rt.wasBackgrounded) return
        rt.wasBackgrounded = false
        probeConnectedSockets(rt, probeTimeoutMs)
    }

    /** A question that waits for an answer. [isWantedAgain]: the network changed meanwhile, so its answer proves nothing about the new one. */
    internal class SocketProbe(val baselineInboundMs: Long) { var isWantedAgain = false }

    /** Asks every connected computer for an answer, and replaces the connection of one that stays silent. */
    fun probeConnectedSockets(rt: LiveGoatCoreClientRuntime, probeTimeoutMs: Long) {
        for ((envId, attached) in rt.attachedSockets.entries.copyWhileShared()) probeSocket(rt, envId, attached, probeTimeoutMs)
    }

    private fun probeSocket(rt: LiveGoatCoreClientRuntime, envId: String, attached: LiveGoatCoreClientRuntime.AttachedSocket, probeTimeoutMs: Long) {
        val lastInboundMs = rt.lastInboundFrameMsByEnv[envId] ?: 0L
        val probe = SocketProbe(lastInboundMs)
        synchronized(rt.probingSockets) {
            // One question at a time, unless the last one is answered already.
            val open = rt.probingSockets[attached.socketId]
            if (open != null && lastInboundMs <= open.baselineInboundMs) {
                open.isWantedAgain = true
                return
            }
            rt.probingSockets[attached.socketId] = probe
        }
        fun close() = synchronized(rt.probingSockets) {
            if (rt.probingSockets[attached.socketId] === probe) rt.probingSockets.remove(attached.socketId)
            probe.isWantedAgain
        }
        val probeSubId = "probe-$envId-${rt.zombieProbeCounter.getAndIncrement()}"
        val probeFrame = JSONObject().put("type", LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS).put("subId", probeSubId)
        if (!rt.sendFireAndForgetFrame(envId, probeFrame)) {
            close()
            teardownZombieSocket(rt, envId, attached, "zombie_probe_send_failed")
            return
        }
        rt.scope.launch {
            var isWantedAgain = false
            try { delay(probeTimeoutMs) } finally { isWantedAgain = close() }
            if (rt.attachedSockets[envId] != attached) return@launch
            if ((rt.lastInboundFrameMsByEnv[envId] ?: 0L) <= probe.baselineInboundMs) {
                GoatCoreLog.w("Foreground zombie socket detected env=$envId socket=${attached.socketId}; recycling")
                teardownZombieSocket(rt, envId, attached, "zombie_probe_timeout")
            } else {
                rt.unsubscribeOnHost(envId, probeSubId)
                if (isWantedAgain) probeSocket(rt, envId, attached, probeTimeoutMs)
            }
        }
    }

    private fun teardownZombieSocket(
        rt: LiveGoatCoreClientRuntime,
        envId: String,
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        reason: String,
    ) {
        synchronized(rt.dialLock(envId)) {
            if (rt.attachedSockets[envId] != attached) return
            runCatching { rt.bridge.closePenSocket(attached.socketId, 1006, reason) }
            rt.handleTerminalSocketClose(
                envId = envId,
                socketId = attached.socketId,
                attachmentEpoch = attached.attachmentEpoch,
                closeCode = 1006,
                explicitRefusalReason = null,
            )
        }
        rt.reconnect.retryOfflineHostsImmediately(reason)
    }

    /**
     * Builds canonical `subscribe_cards` params matching RN `shellMethod.ts:852-857` and Rust
     * `crates/goat2-host-ws/src/ws/connection/dispatch.rs:39`:
     * - When `cursor` (`after`) is null/blank: sends bounded `projectPage: {"kind":"initial","sort":"settled","launchChildren":true}`
     *   (unless an explicit page request like `next`/`list` is already present in [existingParamsJson]).
     * - When `cursor` is non-null: ALWAYS strips `projectPage` so the host never rejects the frame with `bad_frame`.
     */
    fun buildSubscribeCardsParams(
        cursor: String?,
        includeRemote: Boolean = true,
        existingParamsJson: String? = null,
    ): JSONObject {
        val obj = existingParamsJson?.takeIf { it.isNotBlank() }?.let {
            runCatching { JSONObject(it) }.getOrNull()
        } ?: JSONObject()
        if (!obj.has("includeRemote")) {
            obj.put("includeRemote", includeRemote)
        }
        if (cursor.isNullOrBlank()) {
            if (!obj.has("projectPage")) {
                obj.put(
                    "projectPage",
                    JSONObject()
                        .put("kind", "initial")
                        .put("sort", "settled")
                        .put("launchChildren", true),
                )
            }
        } else {
            obj.remove("projectPage")
        }
        return obj
    }

    fun loadNextCardPage(
        rt: LiveGoatCoreClientRuntime,
        environmentId: String? = null,
        projectKey: String? = null,
    ): Boolean {
        val nextPage = rt.frames.cardPagesFor(environmentId, projectKey)
            .firstOrNull { it.parentThreadId == null && it.remaining > 0 && !it.before.isNullOrBlank() }
        if (nextPage != null) {
            val subSeq = rt.pageSubCounter.getAndIncrement()
            val pageObj = if (nextPage.isListPage) {
                JSONObject()
                    .put("kind", "list")
                    .put("limit", 50)
                    .put("before", nextPage.before)
                    .apply { nextPage.nodeId?.takeIf { it.isNotBlank() }?.let { put("nodeId", it) } }
            } else {
                JSONObject()
                    .put("kind", "next")
                    .put("sort", "settled")
                    .put("projectId", nextPage.projectId ?: JSONObject.NULL)
                    .put("before", nextPage.before ?: JSONObject.NULL)
                    .apply { nextPage.nodeId?.takeIf { it.isNotBlank() }?.let { put("nodeId", it) } }
            }
            val params = JSONObject().put("includeRemote", true).put("projectPage", pageObj)
            val scopePrefix = if (nextPage.isListPage) "ws:cards:list" else "ws:cards:page"
            val subId = rt.subscribeOnHostWithSubId(
                scopeId = "$scopePrefix:$subSeq",
                environmentId = nextPage.environmentId,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
                params = params,
                cursor = null,
            ) ?: return false
            rt.frames.botRoster.markIgnoredSubscriptionId(subId)
            if (nextPage.isListPage) rt.frames.markListPageSubId(subId)
            return true
        }
        val attached = rt.resolveAttachedSocket(environmentId) ?: return false
        if (!rt.frames.hostSupportsCapability(attached.environmentId, "fleet_thread_pages/1")) return false
        val subSeq = rt.pageSubCounter.getAndIncrement()
        val params = JSONObject()
            .put("includeRemote", true)
            .put("projectPage", JSONObject().put("kind", "list").put("limit", 50))
        val subId = rt.subscribeOnHostWithSubId(
            scopeId = "ws:cards:list:$subSeq",
            environmentId = attached.environmentId,
            topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
            params = params,
            cursor = null,
        ) ?: return false
        rt.frames.botRoster.markIgnoredSubscriptionId(subId)
        rt.frames.markListPageSubId(subId)
        return true
    }

    /**
     * Fetches the next page of folded launch children (`projectPage.kind == "children"`) for a
     * launcher at any nesting depth (local host or remote fleet peer).
     */
    fun loadLaunchChildrenPage(
        rt: LiveGoatCoreClientRuntime,
        parentKey: String,
    ): Boolean {
        val (canonicalEnv, rawParentId) = parseLaunchParentKey(parentKey, rt.activeEnvironmentId.orEmpty())
        if (rawParentId.isEmpty()) return false
        val localNodeMap = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val targetCanonicalEnv = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(canonicalEnv, localNodeMap)
            ?: canonicalEnv
        val matchedPage = rt.frames.cardPagesFor(null, null).firstOrNull { page ->
            val pageParent = page.parentThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: return@firstOrNull false
            if (page.remaining <= 0) return@firstOrNull false
            val pageRawParent = HostScopedThreadId.parse(pageParent, page.nodeId ?: page.environmentId).threadId
            if (pageRawParent != rawParentId) return@firstOrNull false
            val pageEnv = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(
                page.nodeId?.trim()?.takeIf { it.isNotEmpty() },
                localNodeMap,
            ) ?: page.environmentId
            targetCanonicalEnv.isEmpty() || pageEnv == targetCanonicalEnv
        }

        val transportEnv: String
        val wireNodeId: String?
        val beforeCursor: String?
        if (matchedPage != null) {
            transportEnv = matchedPage.environmentId
            wireNodeId = matchedPage.nodeId?.trim()?.takeIf { it.isNotEmpty() }
                ?.takeUnless { rt.frames.isLocalEnvironmentNode(transportEnv, it) }
            beforeCursor = matchedPage.before?.trim()?.takeIf { it.isNotEmpty() }
        } else {
            val threads = rt.workspaceFlow.value.threads
            val launcher = threads.firstOrNull { t ->
                val parsed = HostScopedThreadId.parse(t.id, t.environmentId)
                parsed.threadId == rawParentId && (targetCanonicalEnv.isEmpty() || t.environmentId == targetCanonicalEnv)
            }
            if (launcher != null && launcher.childrenTotal > 0) {
                val loadedChildren = threads.count { candidate ->
                    val parentRaw = candidate.parentThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: return@count false
                    val pParsed = HostScopedThreadId.parse(parentRaw, candidate.parentEnvironmentId ?: candidate.environmentId)
                    pParsed.threadId == rawParentId &&
                        (pParsed.environmentId.isEmpty() || pParsed.environmentId == launcher.environmentId)
                }
                if (loadedChildren >= launcher.childrenTotal) return false
            }
            val remoteHub = targetCanonicalEnv.takeIf { it.isNotEmpty() }?.let { rt.frames.remoteCardHub(it) }
            val resolvedEnv = remoteHub?.first
                ?: rt.resolveAttachedSocket(targetCanonicalEnv.takeIf { it.isNotEmpty() })?.environmentId
                ?: return false
            val supportsLaunchPages = rt.frames.hostSupportsCapability(resolvedEnv, "launch_pages/1") ||
                rt.frames.hostSupportsCapability(resolvedEnv, "launch_pages/2")
            if (!supportsLaunchPages) return false
            transportEnv = resolvedEnv
            wireNodeId = if (targetCanonicalEnv.isNotEmpty() && targetCanonicalEnv != resolvedEnv) {
                (rt.frames.remoteCardWireNodeId(targetCanonicalEnv) ?: targetCanonicalEnv)
                    .takeUnless { rt.frames.isLocalEnvironmentNode(resolvedEnv, it) }
            } else {
                null
            }
            beforeCursor = null
        }

        val subSeq = rt.pageSubCounter.getAndIncrement()
        val scopeId = "ws:cards:page:launch:$subSeq"
        val pageObj = JSONObject()
            .put("kind", "children")
            .put("parentThreadId", rawParentId)
            .put("before", beforeCursor ?: JSONObject.NULL)
            .apply { wireNodeId?.let { put("nodeId", it) } }
        val params = JSONObject()
            .put("includeRemote", true)
            .put("projectPage", pageObj)
        val subId = rt.subscribeOnHostWithSubId(
            scopeId = scopeId,
            environmentId = transportEnv,
            topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
            params = params,
            cursor = null,
        ) ?: return false
        rt.rpcCoordinator.removeScope(transportEnv, scopeId)
        rt.frames.botRoster.markIgnoredSubscriptionId(subId)
        return true
    }

    private fun parseLaunchParentKey(parentKey: String, defaultEnvId: String): Pair<String, String> {
        val trimmed = parentKey.trim()
        if (trimmed.isEmpty()) return defaultEnvId.trim() to ""
        val escapedIdx = trimmed.indexOf("::$")
        if (escapedIdx >= 0) {
            val parsed = HostScopedThreadId.parse(trimmed.substring(escapedIdx), defaultEnvId)
            return parsed.environmentId.ifBlank { defaultEnvId.trim() } to parsed.threadId
        }
        val remotePrefix = "goat2-remote:"
        val remoteIdx = trimmed.indexOf(remotePrefix)
        if (remoteIdx >= 0) {
            val rest = trimmed.substring(remoteIdx + remotePrefix.length)
            val sep = rest.indexOf(':')
            if (sep > 0 && sep < rest.lastIndex) {
                return rest.substring(0, sep).trim() to rest.substring(sep + 1).trim()
            }
        }
        val singleColon = trimmed.indexOf(':')
        val doubleColon = trimmed.indexOf(HostScopedThreadId.DELIMITER)
        val candidate = if (singleColon > 0 && (doubleColon < 0 || singleColon < doubleColon)) {
            val envPrefix = trimmed.substring(0, singleColon).trim()
            val rest = trimmed.substring(singleColon + 1).trim()
            val parsed = HostScopedThreadId.parse(rest, envPrefix)
            return parsed.environmentId.ifBlank { envPrefix } to parsed.threadId
        } else {
            trimmed
        }
        val parsed = HostScopedThreadId.parse(candidate, defaultEnvId)
        return parsed.environmentId.ifBlank { defaultEnvId.trim() } to parsed.threadId
    }

    fun touchThreadFlow(rt: LiveGoatCoreClientRuntime, scopedId: String) {
        if (scopedId.isBlank()) return
        synchronized(rt.threadFlowLruLock) { rt.threadFlowLru[scopedId] = rt.clockMs() }
    }

    fun evictIdleThreadFlowsIfNeeded(
        rt: LiveGoatCoreClientRuntime,
        maxEntries: Int = LiveGoatCoreClientRuntime.MAX_CACHED_THREAD_FLOWS,
    ) {
        val cap = maxEntries.coerceAtLeast(0)
        if (rt.threadFlows.size <= cap) return
        val candidates = synchronized(rt.threadFlowLruLock) {
            val ordered = ArrayList<String>(rt.threadFlowLru.size + rt.threadFlows.size)
            for (k in rt.threadFlowLru.keys) ordered.add(k)
            for (k in rt.threadFlows.keys) if (!rt.threadFlowLru.containsKey(k)) ordered.add(k)
            ordered
        }
        var currentSize = rt.threadFlows.size
        for (scopedId in candidates) {
            if (currentSize <= cap) break
            val flow = rt.threadFlows[scopedId] ?: run {
                synchronized(rt.threadFlowLruLock) { rt.threadFlowLru.remove(scopedId) }
                continue
            }
            if (isThreadProtectedFromEviction(rt, scopedId, flow)) continue
            unsubscribeThreadScoped(rt, scopedId)
            if (rt.threadFlows.remove(scopedId, flow)) {
                currentSize -= 1
                rt.streamingDeltaFlows.remove(scopedId)
                rt.screenThreads.remove(scopedId)
                rt.withoutInherited.remove(scopedId)
                rt.latestSeqByThread.remove(scopedId)
                rt.oldestLoadedSeqByThread.remove(scopedId)
                rt.outboxSync.evictThread(scopedId)
                rt.frames.evictThread(scopedId)
                synchronized(rt.threadFlowLruLock) { rt.threadFlowLru.remove(scopedId) }
            }
        }
    }

    private fun isThreadProtectedFromEviction(
        rt: LiveGoatCoreClientRuntime,
        scopedId: String,
        flow: MutableStateFlow<ThreadDetailSnapshot?>,
    ): Boolean {
        if (flow.subscriptionCount.value > 0) return true
        val parsed = HostScopedThreadId.parse(scopedId, rt.activeEnvironmentId.orEmpty())
        if (parsed.environmentId.isNotEmpty() && rt.activeThreadIdsByEnv[parsed.environmentId] == parsed.threadId) return true
        val snap = flow.value
        return snap != null && (snap.isStreaming || snap.outbox.isNotEmpty())
    }

    fun ensureThreadSubscribed(
        rt: LiveGoatCoreClientRuntime,
        scoped: HostScopedThreadId,
        loadInitialPage: Boolean = true,
    ) {
        if (scoped.environmentId.isEmpty() || scoped.threadId.isEmpty()) return
        touchThreadFlow(rt, scoped.compositeId)
        val loader = rt.outboxSync.openLoader.also { it.attach(rt) }
        val targetEnv = resolveTransportAndMachine(rt, scoped.environmentId).first
        if (targetEnv == null || !rt.attachedSockets.containsKey(targetEnv) || !rt.isConnected(scoped.environmentId)) {
            val snap = rt.threadFlows[scoped.compositeId]?.value
            if (snap == null || (!snap.hasLoadedHistory && snap.items.isEmpty())) {
                rt.scope.launch { rt.outboxSync.hydrateCachedBaselineOnly(scoped.compositeId) }
            }
            return
        }
        rt.frames.threadFrames.onReplayGap = { threadId, gap -> rt.scope.launch { ThreadReplayGapFiller.fill(rt, threadId, gap) } }
        val isSubscribed = scoped.compositeId in rt.subscribedThreads
        val needsPage = loader.needsPage(scoped.compositeId)
        // A thread the phone knows goes on from its last line at once. The page only checks it, beside the live lines.
        val goesOn = !isSubscribed && rt.threadFlows[scoped.compositeId]?.value?.hasLoadedHistory == true && rt.frames.threadCursorFor(scoped.compositeId) != null
        if (goesOn) subscribeThread(rt, scoped)
        // Whoever only wants to subscribe again still gets the page of a thread on screen that never got one.
        val loadsPage = loadInitialPage || (needsPage && rt.screenThreads[scoped.compositeId] == true)
        when {
            loadsPage && (needsPage || !isSubscribed) -> loader.open(rt, scoped) { subscribeThread(rt, scoped) }
            !isSubscribed -> subscribeThread(rt, scoped)
        }
    }

    private fun subscribeThread(rt: LiveGoatCoreClientRuntime, scoped: HostScopedThreadId) {
        // The connection can have changed while the first page was on its way.
        val (targetEnv, machineRef) = resolveTransportAndMachine(rt, scoped.environmentId)
        if (targetEnv == null || !rt.attachedSockets.containsKey(targetEnv) || !rt.isConnected(scoped.environmentId)) return
        if (rt.subscribedThreads.add(scoped.compositeId)) {
            val savedCursor = rt.frames.threadCursorFor(scoped.compositeId)
            rt.frames.coverage.subscribes(scoped.compositeId, hasCursor = savedCursor != null)
            val params = JSONObject().apply {
                put("threadId", scoped.threadId)
                machineRef?.let { put("machine", it) }
                // The phone's window: up to three turns and 128 KiB, in batches, not the desktop's ten turns and 1 MiB line by line.
                put("compactWindow", true)
                put("acceptBatches", true)
                // The registered parameters are sent again with a newer cursor after every reconnect, so the flag is
                // always here. A host reads it only together with a cursor (goat2-host-ws `ws/replay.rs:637-665`).
                put("allowReplayGap", true)
                // A fork starts with the conversation it was made from. The host leaves it out unless asked.
                put("includeInherited", scoped.compositeId !in rt.withoutInherited)
            }
            val subId = rt.subscribeOnHostWithSubId(
                scopeId = "thread:${scoped.compositeId}",
                environmentId = targetEnv,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD,
                params = params,
                cursor = savedCursor,
            )
            if (subId != null) {
                rt.threadSubIdsByScopedId[scoped.compositeId] = targetEnv to subId
            } else {
                rt.subscribedThreads.remove(scoped.compositeId)
            }
        }
    }

    fun unsubscribeThread(rt: LiveGoatCoreClientRuntime, environmentId: String, rawThreadId: String) {
        if (environmentId.isBlank() || rawThreadId.isBlank()) return
        unsubscribeThreadScoped(rt, HostScopedThreadId.format(environmentId, rawThreadId))
    }

    private fun unsubscribeThreadScoped(rt: LiveGoatCoreClientRuntime, scopedId: String) {
        rt.outboxSync.openLoader.leave(scopedId)
        rt.subscribedThreads.remove(scopedId)
        val subEntry = rt.threadSubIdsByScopedId.remove(scopedId) ?: return
        rt.rpcCoordinator.removeScope(subEntry.first, "thread:$scopedId")
        rt.unsubscribeOnHost(subEntry.first, subEntry.second)
    }

    /** The thread on screen stays known while the app is away. The presence frame leaves it out until then. */
    fun reportVisibility(rt: LiveGoatCoreClientRuntime, value: Boolean) {
        rt.visible = value
        rt.attachedSockets.values.forEach { reportPresence(rt, it) }
    }

    fun setActiveThreadPresence(rt: LiveGoatCoreClientRuntime, environmentId: String, rawThreadId: String) {
        if (environmentId.isBlank() || rawThreadId.isBlank()) return
        val prev = rt.activeThreadIdsByEnv.put(environmentId, rawThreadId)
        if (prev != rawThreadId) rt.attachedSockets[environmentId]?.let { reportPresence(rt, it) }
        // A page above this thread may have closed. The app's gate hands out one flow for each thread, so observing it again
        // does not reach this client.
        subscribeAgainForScreen(rt, HostScopedThreadId(environmentId, rawThreadId))
    }

    private fun subscribeAgainForScreen(rt: LiveGoatCoreClientRuntime, scoped: HostScopedThreadId) {
        val loadsPage = rt.screenThreads[scoped.compositeId] ?: return
        if (scoped.compositeId in rt.subscribedThreads || !rt.threadFlows.containsKey(scoped.compositeId)) return
        ensureThreadSubscribed(rt, scoped, loadInitialPage = loadsPage)
    }

    fun enterThread(rt: LiveGoatCoreClientRuntime, environmentId: String, rawThreadId: String, screen: Any) {
        if (environmentId.isBlank() || rawThreadId.isBlank()) return
        rt.threadScreens.compute(HostScopedThreadId.format(environmentId, rawThreadId)) { _, screens -> screens.orEmpty() + screen }
        setActiveThreadPresence(rt, environmentId, rawThreadId)
    }

    /** False while another screen still shows the thread: a page that slides out leaves after the next one came. */
    fun leaveThread(rt: LiveGoatCoreClientRuntime, environmentId: String, rawThreadId: String, screen: Any): Boolean {
        if (environmentId.isBlank() || rawThreadId.isBlank()) return false
        rt.threadScreens.computeIfPresent(HostScopedThreadId.format(environmentId, rawThreadId)) { _, screens -> (screens - screen).ifEmpty { null } }
        return clearActiveThreadPresence(rt, environmentId, rawThreadId)
    }

    fun resubscribeThread(rt: LiveGoatCoreClientRuntime, environmentId: String, rawThreadId: String) {
        unsubscribeThread(rt, environmentId, rawThreadId)
        setActiveThreadPresence(rt, environmentId, rawThreadId)
    }

    /** Without a thread, everything on screen counts as left. False when a screen still shows the named thread. */
    fun clearActiveThreadPresence(
        rt: LiveGoatCoreClientRuntime,
        environmentId: String? = null,
        rawThreadId: String? = null,
    ): Boolean {
        if (environmentId == null) {
            rt.threadScreens.clear()
            if (rt.activeThreadIdsByEnv.isEmpty()) return true
            val cleared = rt.activeThreadIdsByEnv.entries.map { it.key to it.value }
            rt.activeThreadIdsByEnv.clear()
            rt.attachedSockets.values.forEach { reportPresence(rt, it) }
            for ((env, tid) in cleared) unsubscribeThread(rt, env, tid)
            evictIdleThreadFlowsIfNeeded(rt)
            return true
        }
        if (rawThreadId == null) {
            val clearedThreadId = rt.activeThreadIdsByEnv.remove(environmentId)
            if (clearedThreadId != null) {
                rt.threadScreens.remove(HostScopedThreadId.format(environmentId, clearedThreadId))
                rt.attachedSockets[environmentId]?.let { reportPresence(rt, it) }
                unsubscribeThread(rt, environmentId, clearedThreadId)
                evictIdleThreadFlowsIfNeeded(rt)
            }
            return true
        }
        if (!rt.threadScreens[HostScopedThreadId.format(environmentId, rawThreadId)].isNullOrEmpty()) return false
        if (rt.activeThreadIdsByEnv.remove(environmentId, rawThreadId)) {
            rt.attachedSockets[environmentId]?.let { reportPresence(rt, it) }
        }
        if (rt.activeThreadIdsByEnv[environmentId] != rawThreadId) {
            unsubscribeThread(rt, environmentId, rawThreadId)
            evictIdleThreadFlowsIfNeeded(rt)
        }
        return true
    }

    fun reportPresenceForAll(rt: LiveGoatCoreClientRuntime) {
        rt.attachedSockets.values.forEach { reportPresence(rt, it) }
    }

    fun reportPresence(rt: LiveGoatCoreClientRuntime, attached: LiveGoatCoreClientRuntime.AttachedSocket) {
        synchronized(rt.presenceLock) {
            if (rt.onAlertFrame == null || rt.attachedSockets[attached.environmentId] != attached) return
            val activeThreads = JSONArray().apply {
                if (rt.visible) {
                    rt.activeThreadIdsByEnv[attached.environmentId]?.takeIf { it.isNotBlank() }?.let(::put)
                }
            }
            val frame = JSONObject().put("type", "set_client_presence")
                .put("seq", rt.presenceSequence.incrementAndGet()).put("deviceKind", "mobile")
                .put("focused", rt.visible).put("visible", rt.visible)
                .put("activeThreadIds", activeThreads).put("voiceActive", false)
                .put("bannersDeliverable", true)
            runCatching { rt.bridge.sendRawTextFrame(attached.socketId, frame.toString()) }
                .onFailure { GoatCoreLog.w("Could not send phone presence") }
        }
    }

    private fun nodeIds(id: String, vararg others: String?): Set<String> = others.filterNotNull().filterTo(LinkedHashSet()) { it.isNotBlank() && it != id }

    fun rebuildHostList(rt: LiveGoatCoreClientRuntime) {
        val activeId = rt.activeEnvironmentId
        val localHosts = rt.allHostsProvider()
        val fleetMachines = rt.frames.fleetState.allMachines()
        val localFleetByHub = fleetMachines.filter { it.isLocalHub }.associateBy { it.hubEnvironmentId }
        val knownIds = HashSet<String>(localHosts.size * 2)
        val summaries = ArrayList<HostConnectionSummary>(localHosts.size + fleetMachines.size)
        val newTaskEnvs = ArrayList<NewTaskEnvironment>(localHosts.size + fleetMachines.size)
        for (host in localHosts) {
            knownIds.add(host.environmentId)
            knownIds.add(host.nodeId)
            val online = rt.attachedSockets.containsKey(host.environmentId)
            val localFleet = localFleetByHub[host.environmentId]
            summaries.add(
                HostConnectionSummary(
                    id = host.environmentId,
                    name = host.label,
                    routeKind = if (online) host.routeKind else ConnectionRouteKind.OFFLINE,
                    endpointSummary = host.direct.firstOrNull() ?: host.relays.firstOrNull().orEmpty(),
                    isActive = host.environmentId == activeId,
                    isOnline = online,
                    authExpired = rt.reconnect.isRevoked(host.environmentId),
                    activeThreadCount = localFleet?.activeThreadCount ?: 0,
                    nodeIds = nodeIds(host.environmentId, host.nodeId, localFleet?.nodeId, localFleet?.penNodeId),
                ),
            )
            newTaskEnvs.add(
                NewTaskEnvironment(
                    environmentId = host.environmentId,
                    label = host.label,
                    phase = newTaskHostPhase(rt, host),
                    statusText = host.direct.firstOrNull() ?: host.relays.firstOrNull().orEmpty(),
                ),
            )
        }
        for (peer in fleetMachines) {
            if (peer.isLocalHub || peer.nodeId in knownIds || (peer.penNodeId.isNotEmpty() && peer.penNodeId in knownIds)) continue
            knownIds.add(peer.nodeId)
            if (peer.penNodeId.isNotEmpty()) knownIds.add(peer.penNodeId)
            summaries.add(
                HostConnectionSummary(
                    id = peer.nodeId,
                    name = peer.name,
                    routeKind = peer.routeKind,
                    endpointSummary = peer.endpointSummary,
                    isActive = peer.nodeId == activeId,
                    isOnline = peer.isOnline,
                    activeThreadCount = peer.activeThreadCount,
                    nodeIds = nodeIds(peer.nodeId, peer.penNodeId),
                ),
            )
            newTaskEnvs.add(
                NewTaskEnvironment(
                    environmentId = peer.nodeId,
                    label = peer.name,
                    phase = if (peer.isOnline) NewTaskConnectionPhase.CONNECTED else NewTaskConnectionPhase.OFFLINE,
                    statusText = peer.endpointSummary,
                    fleet = NewTaskFleetMachine(
                        transportEnvironmentId = peer.hubEnvironmentId,
                        status = if (peer.isOnline) NewTaskFleetStatus.ONLINE else NewTaskFleetStatus.OFFLINE,
                    ),
                ),
            )
        }
        val activeConn = rt.workspaceFlow.value.connectionState as? CoreConnectionState.Connected
        for (envId in rt.attachedSockets.keys) {
            if (envId in knownIds) continue
            knownIds.add(envId)
            val localFleet = localFleetByHub[envId]
            val label = localFleet?.name?.takeIf { it.isNotBlank() }
                ?: activeConn?.takeIf { it.environmentId == envId }?.environmentName
                ?: envId
            summaries.add(
                HostConnectionSummary(
                    id = envId,
                    name = label,
                    routeKind = activeConn?.takeIf { it.environmentId == envId }?.routeKind ?: ConnectionRouteKind.PEN_RELAY,
                    endpointSummary = localFleet?.endpointSummary.orEmpty(),
                    isActive = envId == activeId,
                    isOnline = true,
                    activeThreadCount = localFleet?.activeThreadCount ?: 0,
                    nodeIds = nodeIds(envId, localFleet?.nodeId, localFleet?.penNodeId),
                ),
            )
        }
        ThreadLinkClock.note(summaries, rt.clockMs())
        rt.workspaceFlow.update { current -> if (current.hosts == summaries) current else current.copy(hosts = summaries) }
        val projects = rt.frames.allNewTaskProjects()
        rt.newTaskCatalogFlow.value = NewTaskCatalog(
            attached = true,
            hasConnections = newTaskEnvs.isNotEmpty(),
            hasLoadedProjects = projects.isNotEmpty(),
            environments = newTaskEnvs,
            projects = projects,
        )
        // Reconcile per-thread offline state & auto-reload observed/active uncached threads when
        // a remote fleet peer transitions online after its transport socket completed onHostConnected.
        for ((scopedKey, flow) in rt.threadFlows) {
            val parsed = HostScopedThreadId.parse(scopedKey, rt.activeEnvironmentId.orEmpty())
            val env = parsed.environmentId
            val online = env.isNotEmpty() && rt.isConnected(env)
            val wasOffline = flow.value?.isOffline == true
            flow.update { cur -> if (cur == null || cur.isOffline == !online) cur else cur.copy(isOffline = !online) }
            // This runs with every change of the fleet. A load that failed over a working connection waits for Retry, a new
            // connection or the next opening, or a slow link would be asked for the same page again and again.
            val problem = ThreadOpenStore.get(scopedKey)?.problem
            val mayLoad = wasOffline || problem == null || problem == ThreadLoadProblem.CONNECTION_LOST
            val isObservedOrActive = flow.subscriptionCount.value > 0 ||
                (env.isNotEmpty() && rt.activeThreadIdsByEnv[env] == parsed.threadId)
            val (transportEnv, _) = resolveTransportAndMachine(rt, env)
            val socketReady = transportEnv != null &&
                rt.connectedSocketIdsByEnv[transportEnv] == rt.attachedSockets[transportEnv]?.socketId
            if (online && socketReady && isObservedOrActive && mayLoad && rt.outboxSync.needsPage(scopedKey)) {
                ensureThreadSubscribed(rt, parsed, loadInitialPage = true)
            } else if (online && socketReady && rt.activeThreadIdsByEnv[env] == parsed.threadId) {
                // Its computer was offline when the person came back to the thread.
                subscribeAgainForScreen(rt, parsed)
            }
        }
    }

    fun machineRefJson(rt: LiveGoatCoreClientRuntime, machineId: String): JSONObject {
        val trimmed = machineId.trim()
        val allPaired = rt.allHostsProvider()
        val paired = rt.hostLookup(trimmed) ?: allPaired.firstOrNull { it.nodeId == trimmed }
        val summary = rt.workspaceFlow.value.hosts.firstOrNull { it.id == trimmed || it.name == trimmed }
        // P0-01: MachineRef.nodeId MUST be the host device_id UUID (`environmentId`), NEVER `paired.nodeId`
        // (which is the 26-char base32 Pen QR transport identity). Delegate first to RS-9 `wire_resolve_machine_ref`.
        val candidateNodeId = paired?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: summary?.id?.trim()?.takeIf { it.isNotEmpty() }
            ?: trimmed
        val rawNodeId = if (MobileWireFfi.isValidPenNodeId(candidateNodeId)) {
            allPaired.firstOrNull { it.nodeId == candidateNodeId }?.environmentId?.trim().orEmpty()
        } else {
            candidateNodeId
        }
        val ffiHosts = allPaired.map { MobileWireFfi.PairedHost(it.environmentId, it.nodeId, it.label) }
        MobileWireFfi.resolveMachineRef(rawNodeId, ffiHosts)?.let { resolved ->
            val resolvedName = paired?.label?.trim()?.takeIf { it.isNotEmpty() }
                ?: summary?.name?.trim()?.takeIf { it.isNotEmpty() }
                ?: resolved.name
            return JSONObject()
                .put("nodeId", resolved.nodeId)
                .put("name", sanitizeMachineDisplayName(resolvedName, resolved.nodeId))
        }
        val safeNodeId = buildString(rawNodeId.length) {
            for (ch in rawNodeId) {
                val ok = ch in 'A'..'Z' || ch in 'a'..'z' || ch in '0'..'9' || ch == '.' || ch == '_' || ch == '-'
                append(if (ok) ch else '-')
            }
        }
            .trimStart('.', '_', '-')
            .ifEmpty { "host" }
            .take(256)
        val rawName = paired?.label?.trim()?.takeIf { it.isNotEmpty() }
            ?: summary?.name?.trim()?.takeIf { it.isNotEmpty() }
            ?: trimmed.ifEmpty { safeNodeId }
        return JSONObject().put("nodeId", safeNodeId).put("name", sanitizeMachineDisplayName(rawName, safeNodeId))
    }

    private fun sanitizeMachineDisplayName(raw: String, fallback: String): String =
        buildString(raw.length) {
            for (ch in raw) {
                val disallowed = ch.isISOControl() || ch == '\u2028' || ch == '\u2029'
                append(if (disallowed) ' ' else ch)
            }
        }
            .trim()
            .ifEmpty { fallback }
            .take(256)
}
