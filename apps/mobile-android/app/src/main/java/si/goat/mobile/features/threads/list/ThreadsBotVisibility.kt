package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

/**
 * Pure Kotlin 1:1 port of RN bot-thread visibility and collapsible `> Bots · N running` fold:
 * - `packages/contracts/src/goatBotSessionThread.ts`
 * - `packages/client-runtime/src/goatBot/visibility.ts`
 * - `apps/mobile/src/features/threads/goatBotThreadVisibility.ts`
 * - `apps/mobile/src/features/threads/threadListBotsFoldRows.ts`
 */
internal object ThreadsBotVisibility {
    private const val GOAT_BOT_SESSION_PREFIX = "goat-bot-session:"
    private const val CHANNEL_BOT_PREFIX = "channel-bot:"
    private const val CHANNEL_MEMBER_BOT_PREFIX = "channel-member-bot:"
    private const val CHANNEL_WORKER_PREFIX = "channel-worker:"
    private const val REMOTE_CHANNEL_WORKER_PREFIX = "remote-channel-worker:"
    private const val CHANNEL_CHILD_WORK_PREFIX = "channel-child-work:"

    fun isGoatBotConversationThreadId(rawThreadId: String): Boolean =
        rawThreadId.startsWith(GOAT_BOT_SESSION_PREFIX) ||
            rawThreadId.startsWith(CHANNEL_BOT_PREFIX) ||
            rawThreadId.startsWith(CHANNEL_MEMBER_BOT_PREFIX)

    fun isChannelWorkerThreadId(rawThreadId: String): Boolean =
        rawThreadId.startsWith(CHANNEL_WORKER_PREFIX)

    fun isRemoteChannelWorkerThreadId(rawThreadId: String): Boolean =
        rawThreadId.startsWith(REMOTE_CHANNEL_WORKER_PREFIX)

    fun isGoatBotThreadId(rawThreadId: String): Boolean =
        isGoatBotConversationThreadId(rawThreadId) ||
            isChannelWorkerThreadId(rawThreadId) ||
            isRemoteChannelWorkerThreadId(rawThreadId)

    /**
     * Collects known bot session thread keys (both raw and scoped `envId::rawId`) from the live
     * bot roster so UUID-backed bot session threads (`thr_...`) are excluded even when a card omits
     * `botSession: true`.
     */
    fun knownBotSessionKeys(bots: List<BotSummary>): Set<String> {
        if (bots.isEmpty()) return emptySet()
        val keys = HashSet<String>(bots.size * 2)
        for (bot in bots) {
            val raw = bot.sessionThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: continue
            val envHint = bot.rosterEnvironmentId?.trim().orEmpty()
            val parsed = HostScopedThreadId.parse(raw, envHint)
            if (parsed.threadId.isEmpty()) continue
            if (parsed.environmentId.isNotEmpty()) {
                keys.add(HostScopedThreadId.format(parsed.environmentId, parsed.threadId))
            } else {
                keys.add(parsed.threadId)
            }
        }
        return keys
    }

    /**
     * Computes scoped thread IDs that must be excluded from `Priority`, `Threads`, `Working`,
     * `Snoozed`, and `Settled` in browse mode (`goatBotObservationThreadKeys` + `foldedThreadKeys`).
     */
    fun computeHiddenBotThreadIds(
        threads: List<ThreadSummary>,
        metaMap: Map<String, ThreadListItemMetadata>,
        knownBotSessions: Set<String>,
    ): Set<String> {
        if (threads.isEmpty()) return emptySet()
        val seeds = HashSet<String>()
        val childrenByParent = HashMap<String, MutableList<String>>()
        val loadedByScoped = HashSet<String>(threads.size * 2)
        val scopedByRaw = HashMap<String, String>(threads.size * 2)

        for (thread in threads) {
            loadedByScoped.add(thread.id)
            val rawId = HostScopedThreadId.parse(thread.id, thread.environmentId).threadId
            scopedByRaw.putIfAbsent(rawId, thread.id)
        }

        for (thread in threads) {
            val meta = metaMap[thread.id]
            val rawId = HostScopedThreadId.parse(thread.id, thread.environmentId).threadId
            val promoted = meta?.launchedByKind == "promotion"

            val isDirectBotSeed = isGoatBotConversationThreadId(rawId) ||
                thread.id in knownBotSessions ||
                rawId in knownBotSessions ||
                meta?.isBotSession == true ||
                meta?.isHiddenBotObservation == true ||
                (!promoted && isBotDispatchedWork(thread, rawId, meta, knownBotSessions))

            if (isDirectBotSeed) {
                seeds.add(thread.id)
                continue
            }
            if (promoted) continue

            for (parent in observedParents(thread, meta, loadedByScoped, scopedByRaw)) {
                val parentRaw = HostScopedThreadId.parse(parent, thread.environmentId).threadId
                if (parent !in loadedByScoped && (isGoatBotThreadId(parentRaw) || parentRaw in knownBotSessions || parent in knownBotSessions)) {
                    seeds.add(parent)
                }
                childrenByParent.getOrPut(parent) { mutableListOf() }.add(thread.id)
            }
        }

        if (seeds.isEmpty()) return emptySet()
        val hidden = HashSet<String>(seeds)
        val stack = ArrayDeque<String>(seeds)
        while (stack.isNotEmpty()) {
            val current = stack.removeLast()
            for (child in childrenByParent[current].orEmpty()) {
                if (hidden.add(child)) stack.addLast(child)
            }
        }
        return hidden
    }

    /**
     * The threads that get no row of their own while browsing (RN `hiddenGoatBotThreadKeysAtom`): the bots' threads unless
     * [showBotThreads], and always the ones the bots fold shows ([folded]), so no thread is listed twice.
     */
    fun unlistedThreadIds(
        threads: List<ThreadSummary>,
        metaMap: Map<String, ThreadListItemMetadata>,
        knownBotSessions: Set<String>,
        folded: List<ThreadSummary>,
        showBotThreads: Boolean,
    ): Set<String> {
        val foldedIds = folded.mapTo(HashSet()) { it.id }
        if (showBotThreads) return withAgentChildren(foldedIds, threads, metaMap)
        val hidden = computeHiddenBotThreadIds(threads, metaMap, knownBotSessions)
        return if (foldedIds.isEmpty()) hidden else hidden + foldedIds
    }

    /** [rootIds] and every subagent and delegated child below them (RN `foldedThreadKeys`). */
    private fun withAgentChildren(
        rootIds: Set<String>,
        threads: List<ThreadSummary>,
        metaMap: Map<String, ThreadListItemMetadata>,
    ): Set<String> {
        if (rootIds.isEmpty()) return emptySet()
        val loadedIds = threads.mapTo(HashSet()) { it.id }
        val scopedByRaw = HashMap<String, String>()
        threads.forEach { scopedByRaw.putIfAbsent(HostScopedThreadId.parse(it.id, it.environmentId).threadId, it.id) }
        val childrenByParent = HashMap<String, MutableList<String>>()
        for (thread in threads) {
            val meta = metaMap[thread.id] ?: continue
            if (!meta.isSubagent && meta.launchedByVia != "delegate_task") continue
            observedParents(thread, meta, loadedIds, scopedByRaw).forEach { childrenByParent.getOrPut(it) { mutableListOf() }.add(thread.id) }
        }
        val found = HashSet(rootIds)
        val stack = ArrayDeque(rootIds)
        while (stack.isNotEmpty()) childrenByParent[stack.removeLast()].orEmpty().forEach { if (found.add(it)) stack.addLast(it) }
        return found
    }

    private fun isBotDispatchedWork(
        thread: ThreadSummary,
        rawId: String,
        meta: ThreadListItemMetadata?,
        knownBotSessions: Set<String>,
    ): Boolean {
        if (meta?.botWorkKind != null || meta?.isCodingBotWork == true) return true
        if (isChannelWorkerThreadId(rawId) || isRemoteChannelWorkerThreadId(rawId)) return true
        if (isGoatBotLaunch(thread, meta, knownBotSessions)) return true
        if (rawId.startsWith(CHANNEL_CHILD_WORK_PREFIX) && meta?.worktreePath == null && isGoatBotLaunch(thread, meta, knownBotSessions)) {
            return true
        }
        return false
    }

    private fun isGoatBotLaunch(
        thread: ThreadSummary,
        meta: ThreadListItemMetadata?,
        knownBotSessions: Set<String>,
    ): Boolean {
        if (meta?.launchedByKind != "launch" || meta.launchedByVia == "delegate_task") return false
        if (meta.launchedByWorkKind != null) return true
        val parentRaw = meta.rawLaunchedByThreadId?.takeIf { it.isNotBlank() }
            ?: meta.launchedByThreadId?.takeIf { it.isNotBlank() }
            ?: return false
        val parentEnv = meta.rawLaunchedByEnvironmentId?.takeIf { it.isNotBlank() }
            ?: meta.launchedByEnvironmentId?.takeIf { it.isNotBlank() }
            ?: thread.environmentId
        val parsedParent = HostScopedThreadId.parse(parentRaw, parentEnv)
        val scopedParent = HostScopedThreadId.format(parsedParent.environmentId, parsedParent.threadId)
        return isGoatBotConversationThreadId(parsedParent.threadId) ||
            isChannelWorkerThreadId(parsedParent.threadId) ||
            parsedParent.threadId in knownBotSessions ||
            scopedParent in knownBotSessions
    }

    private fun observedParents(
        thread: ThreadSummary,
        meta: ThreadListItemMetadata?,
        loadedByScoped: Set<String>,
        scopedByRaw: Map<String, String>,
    ): List<String> {
        val parents = ArrayList<String>(3)
        fun addParent(rawParentId: String?, envHint: String?) {
            val clean = rawParentId?.trim()?.takeIf { it.isNotEmpty() } ?: return
            if (clean in loadedByScoped) {
                parents.add(clean)
                return
            }
            val env = envHint?.trim()?.takeIf { it.isNotEmpty() } ?: thread.environmentId
            val parsed = HostScopedThreadId.parse(clean, env)
            val scoped = HostScopedThreadId.format(parsed.environmentId, parsed.threadId)
            parents.add(if (scoped in loadedByScoped) scoped else scopedByRaw[parsed.threadId] ?: scoped)
        }
        if (meta?.isSubagent == true) {
            addParent(meta.launchedByThreadId ?: thread.parentThreadId, meta.launchedByEnvironmentId ?: thread.parentEnvironmentId)
        }
        if (meta?.launchedByKind == "launch") {
            addParent(meta.rawLaunchedByThreadId ?: meta.launchedByThreadId, meta.rawLaunchedByEnvironmentId ?: meta.launchedByEnvironmentId)
        }
        if (!meta?.sideChatOfThreadId.isNullOrBlank()) {
            addParent(meta?.sideChatOfThreadId, thread.environmentId)
        }
        if (parents.isEmpty() && !thread.parentThreadId.isNullOrBlank()) {
            addParent(thread.parentThreadId, thread.parentEnvironmentId)
        }
        return parents
    }

    /**
     * Exact port of RN `runningBotCodingThreads` (`threadListBotsFoldRows.ts:11-24`):
     * non-archived bot coding threads (`botWorkKind == "coding"`) with an active run, scoped to
     * the active machine/project filters and sorted newest run first.
     */
    fun collectRunningBotCodingThreads(
        threads: List<ThreadSummary>,
        metaMap: Map<String, ThreadListItemMetadata>,
        selectedMachineId: String?,
        selectedProjectKey: String?,
        hostLabelsById: Map<String, String>,
        grouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
        heldThreadIds: Set<String> = emptySet(),
    ): List<ThreadSummary> {
        if (threads.isEmpty()) return emptyList()
        return threads.filter { thread ->
            if (thread.isArchived) return@filter false
            val meta = metaMap[thread.id]
            if (meta?.launchedByKind == "promotion") return@filter false
            isBotCoding(meta) &&
                (isRunning(thread, meta) || thread.id in heldThreadIds) &&
                threadMatchesMachine(thread, selectedMachineId, hostLabelsById) &&
                threadMatchesProject(thread, selectedProjectKey, grouping, meta)
        }.sortedWith(
            compareByDescending<ThreadSummary> { isRunning(it, metaMap[it.id]) }
                .thenByDescending { it.activeRunStartedAtMs ?: it.updatedEpochMs }
                .thenBy { threadScopeKey(it) },
        )
    }

    fun isBotCoding(meta: ThreadListItemMetadata?): Boolean = meta?.botWorkKind == "coding" || meta?.isCodingBotWork == true

    fun isRunning(thread: ThreadSummary, meta: ThreadListItemMetadata?): Boolean =
        if (meta != null && meta.hasParsedPromptTimestamp) meta.hasActiveRun else meta?.hasActiveRun == true || thread.isRunning

    /** Exact port of RN `dispatchingBot` (`threadListBotsFoldRows.ts:69-99`). */
    fun resolveDispatchingBot(
        thread: ThreadSummary,
        allThreadsById: Map<String, ThreadSummary>,
        metaMap: Map<String, ThreadListItemMetadata>,
        bots: List<BotSummary>,
    ): BotSummary? {
        val seen = HashSet<String>()
        val pending = ArrayDeque<String>()
        pending.addLast(thread.id)
        var step = 0
        while (step < 32 && pending.isNotEmpty()) {
            val id = pending.removeFirst()
            if (!seen.add(id)) continue
            val current = allThreadsById[id] ?: if (step == 0) thread else null
            step++
            if (current != null) {
                val rawCurrent = HostScopedThreadId.parse(current.id, current.environmentId).threadId
                val matched = bots.firstOrNull { !current.botId.isNullOrBlank() && it.id == current.botId }
                    ?: bots.firstOrNull { bot ->
                        val sessionRaw = bot.sessionThreadId?.let { HostScopedThreadId.parse(it, bot.rosterEnvironmentId.orEmpty()).threadId }
                        sessionRaw == rawCurrent && (bot.rosterEnvironmentId.isNullOrBlank() || bot.rosterEnvironmentId == current.environmentId)
                    }
                if (matched != null) return matched
                val meta = metaMap[current.id]
                val launcher = meta?.rawLaunchedByThreadId ?: meta?.launchedByThreadId ?: current.parentThreadId
                if (!launcher.isNullOrBlank()) {
                    val env = meta?.rawLaunchedByEnvironmentId ?: meta?.launchedByEnvironmentId ?: current.parentEnvironmentId ?: current.environmentId
                    val parsed = HostScopedThreadId.parse(launcher, env)
                    pending.addLast(HostScopedThreadId.format(parsed.environmentId, parsed.threadId))
                }
            }
        }
        return null
    }

    /** Who a fold row names (`ThreadListBotsFold.tsx:79`): the bot that started the work, else the main bot. */
    fun botLabel(bot: BotSummary?, bots: List<BotSummary>): String =
        bot?.name?.takeIf { it.isNotBlank() } ?: bots.firstOrNull { it.isMain && it.name.isNotBlank() }?.name ?: "GOAT"
}
