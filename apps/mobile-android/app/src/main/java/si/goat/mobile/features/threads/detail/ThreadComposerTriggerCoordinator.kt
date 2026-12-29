package si.goat.mobile.features.threads.detail

import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.ffi.RustSkillContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.settings.ComputerUsePermissionsResult
import si.goat.mobile.features.settings.GlobalSkillEntry
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.agents.ComposerSkillZones
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.TriggerCandidate
import si.goat.mobile.features.threads.composer.MentionPicksStore
import si.goat.mobile.features.usage.ProviderSlashCommandParser

internal data class SideChatSendCommand(
    val alias: String,
    val prompt: String?,
)

internal data class ComposerLiveTriggerData(
    val skills: List<TriggerCandidate> = emptyList(),
    val fileSuggestions: List<ComposerSuggestion> = emptyList(),
    val appSuggestions: List<ComposerSuggestion> = emptyList(),
    val appRecordsBySuggestionId: Map<String, ComposerContextWireRecord> = emptyMap(),
    val tabs: MentionTargets = MentionTargets(),
    val threadSuggestions: List<ComposerSuggestion> = emptyList(),
    val threadRecordsBySuggestionId: Map<String, ComposerContextWireRecord.Thread> = emptyMap(),
    val pullRequestSuggestions: List<ComposerSuggestion> = emptyList(),
    val computerUseUnavailableReason: String? = null,
    val isLoadingSkills: Boolean = false,
    val isLoadingFiles: Boolean = false,
    val isLoadingApps: Boolean = false,
    val isLoadingThreads: Boolean = false,
    val isLoadingPullRequests: Boolean = false,
)

/**
 * Coordinates live RPC lookups, 30s TTL caching, tracked `ComposerContextWireRecord`s, and
 * `/side` / `/btw` send-intercept for [ThreadViewModel] so `ThreadViewModel.kt` stays slim (<800L).
 */
internal class ThreadComposerTriggerCoordinator(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val clockMs: () -> Long = System::currentTimeMillis,
) {
    private val _liveData = MutableStateFlow(ComposerLiveTriggerData())
    val liveData: StateFlow<ComposerLiveTriggerData> = _liveData.asStateFlow()

    private val trackedContextRecords = ConcurrentHashMap<String, ComposerContextWireRecord>()

    private var skillsCacheKey: String? = null
    private var skillsCachedAtMs: Long = Long.MIN_VALUE
    private var skillsInFlightKey: String? = null
    private var cachedGlobalSkills: List<GlobalSkillEntry> = emptyList()

    private var appsCacheKey: String? = null
    private var appsCachedAtMs: Long = Long.MIN_VALUE
    private var appsInFlightKey: String? = null

    private var cuaPermCachedEnv: String? = null
    private var cuaPermCachedAtMs: Long = Long.MIN_VALUE
    private var cuaPermInFlightEnv: String? = null

    private var fileSearchJob: Job? = null
    private var skillsFetchJob: Job? = null
    private var appFetchJob: Job? = null
    private var cuaPermJob: Job? = null
    private var threadSearchJob: Job? = null
    private var prSearchJob: Job? = null

    fun resolveEnvironmentAndRawThreadId(): Pair<String, String> {
        val parsed = HostScopedThreadId.parse(threadId)
        val envId = parsed.environmentId.ifBlank {
            coreClient.workspace.value.threads.firstOrNull { it.id == threadId }?.environmentId
                ?: coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
                ?: ""
        }
        return envId to parsed.threadId
    }

    fun resolveThreadCwd(): String? {
        val summary = coreClient.workspace.value.threads.firstOrNull { it.id == threadId }
        return summary?.threadCwd?.takeIf { it.isNotBlank() }
            ?: summary?.workspaceRoot?.takeIf { it.isNotBlank() }
    }

    fun isSideChatThread(): Boolean {
        val listClient = coreClient as? ThreadsListClient ?: return false
        val metadata = listClient.threadsListMetadata.value
        val (envId, rawTid) = resolveEnvironmentAndRawThreadId()
        val scopedKey = if (envId.isNotBlank() && rawTid.isNotBlank()) HostScopedThreadId.format(envId, rawTid) else threadId
        val meta = metadata[threadId] ?: metadata[scopedKey] ?: metadata[rawTid] ?: return false
        return meta.isSideChat || !meta.sideChatOfThreadId.isNullOrBlank()
    }

    /** The thread runs on another computer, which this phone reaches through the paired one. Such a thread cannot be cleared. */
    fun isRelayedThread(): Boolean {
        val environmentId = resolveEnvironmentAndRawThreadId().first.ifBlank { null }
        return ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, environmentId).second != null ||
            (coreClient as? ThreadsListClient)?.threadsListMetadata?.value?.get(threadId)?.isRemoteMachine == true
    }

    fun excludedSideChatThreadIds(): Set<String> {
        val listClient = coreClient as? ThreadsListClient ?: return emptySet()
        return listClient.threadsListMetadata.value
            .filterValues { it.isSideChat || !it.sideChatOfThreadId.isNullOrBlank() }
            .keys
    }

    /** The open tabs of the thread's browser, for `@tab:`. */
    fun updateBrowserTabs(tabs: List<Wave11FBrowserTab>) {
        val offered = ComposerDesktopTargets.tabMentions(tabs)
        _liveData.update { if (it.tabs == offered) it else it.copy(tabs = offered) }
    }

    fun trackSelectedRow(row: ComposerPopoverRow) {
        MentionPicksStore.record(row.id, clockMs())
        val record = row.contextRecord ?: return
        trackedContextRecords[record.mentionId] = record
    }

    fun collectContextRecordsForText(text: String): List<ComposerContextWireRecord> =
        ComposerContextWireCodec.collectReferencedContextRecords(
            text = text,
            trackedRecords = trackedContextRecords.values.copyWhileShared(),
        )

    fun clearTrackedContextRecords() {
        trackedContextRecords.clear()
    }

    internal data class TriggerProjection(
        val trigger: ActiveTriggerQuery?,
        val suggestions: List<ComposerSuggestion>,
        val popoverState: ComposerPopoverState?,
        val isSideChat: Boolean,
        val promptSuggestion: si.goat.mobile.core.rpc.ComposerPromptSuggestion?,
        val isPlanMode: Boolean,
        val resolvedEnvironmentId: String,
        val resolvedRawThreadId: String,
    )

    internal fun projectTriggerAndPopover(
        draftText: String,
        cursorOffset: Int?,
        dismissedPopoverTrigger: ActiveTriggerQuery?,
        effectiveSnapshot: si.goat.mobile.features.threads.ThreadDetailSnapshot?,
        liveTriggerData: ComposerLiveTriggerData,
        hasBoard: Boolean,
    ): TriggerProjection {
        val cursor = cursorOffset?.coerceIn(0, draftText.length) ?: draftText.length
        val trigger = detectActiveComposerTrigger(draftText, cursor)
        val popoverActive = trigger != null && trigger != dismissedPopoverTrigger
        val isSideChat = isSideChatThread()
        val (envId, rawTid) = resolveEnvironmentAndRawThreadId()
        val selection = effectiveSnapshot?.composerSelection ?: si.goat.mobile.features.threads.ComposerSelection()
        val providerCatalog = ProviderSlashCommandParser.resolveFor(
            environmentId = envId,
            providerInstanceId = selection.providerInstanceId,
            modelId = selection.modelId,
            cwd = resolveThreadCwd(),
        )
        val liveCombined = liveTriggerData.fileSuggestions +
            liveTriggerData.appSuggestions +
            liveTriggerData.tabs.suggestions +
            liveTriggerData.threadSuggestions +
            liveTriggerData.pullRequestSuggestions
        val effectiveSkills = ComposerSkillZones.candidates(
            global = cachedGlobalSkills,
            provider = providerCatalog.skills + ProviderSlashCommandParser.allSkillsForEnvironment(envId, resolveThreadCwd()),
        )
        // Before the catalog arrives, the name of the provider is what is known.
        val place = RustSkillContext(
            providerCatalog.driver ?: selection.providerInstanceId.takeUnless { it.isNullOrBlank() },
            if (popoverActive) MentionPicksStore.usage() else emptyList(),
            clockMs(),
        )
        val mergedSuggestions = if (popoverActive) {
            mergeLiveComposerSuggestions(
                threadId = threadId,
                snapshotSuggestions = effectiveSnapshot?.suggestions.orEmpty(),
                liveSuggestions = liveCombined,
                workspaceThreads = coreClient.workspace.value.threads,
                availableModels = effectiveSnapshot?.availableModels.orEmpty(),
                liveSkills = effectiveSkills.filter { it.skill?.enabled != false && it.skill?.userInvocable != false },
                excludedThreadIds = excludedSideChatThreadIds(),
                currentEnvironmentId = envId,
            )
        } else {
            emptyList()
        }
        val suggestions = if (popoverActive) filterComposerSuggestions(mergedSuggestions, trigger) else emptyList()
        // Only the provider's own word counts: a computer with Plan off refuses the change (merge_back.rs:218).
        val providerOffersPlan = providerCatalog.providerOffersPlan
        val isLoadingTrigger = when (trigger?.trigger) {
            SuggestionTrigger.SKILL -> liveTriggerData.isLoadingSkills
            SuggestionTrigger.MENTION -> liveTriggerData.isLoadingFiles || liveTriggerData.isLoadingApps || liveTriggerData.isLoadingThreads || liveTriggerData.isLoadingSkills
            SuggestionTrigger.PULL_REQUEST -> liveTriggerData.isLoadingPullRequests
            else -> false
        }
        val popoverState = if (popoverActive) {
            buildComposerPopoverState(
                activeTrigger = trigger,
                suggestions = mergedSuggestions,
                hasBoard = hasBoard,
                offersSideChat = !isSideChat,
                offersClear = !isSideChat && !isRelayedThread(),
                offersFork = !isSideChat,
                offersPlanMode = false,
                providerOffersPlan = false,
                reservesFork = !isSideChat,
                hasCompactableConversation = effectiveSnapshot?.items?.isNotEmpty() == true,
                providerDriver = providerCatalog.driver,
                providerCommands = providerCatalog.slashCommands,
                skills = effectiveSkills,
                recordsBySuggestionId = liveTriggerData.appRecordsBySuggestionId + liveTriggerData.tabs.records + liveTriggerData.threadRecordsBySuggestionId,
                computerUseUnavailableReason = liveTriggerData.computerUseUnavailableReason,
                isLoading = isLoadingTrigger,
                bots = if (isRelayedThread()) emptyList() else mentionableBots(coreClient.workspace.value, envId, rawTid),
                place = place,
                recentIds = MentionPicksStore.recentIds(clockMs()),
            )
        } else {
            null
        }
        return TriggerProjection(
            trigger = trigger,
            suggestions = suggestions,
            popoverState = popoverState,
            isSideChat = isSideChat,
            promptSuggestion = si.goat.mobile.core.rpc.PromptSuggestionFrameStore.get(envId, rawTid),
            isPlanMode = selection.mode.equals("plan", ignoreCase = true),
            resolvedEnvironmentId = envId,
            resolvedRawThreadId = rawTid,
        )
    }

    fun onActiveTriggerChanged(trigger: ActiveTriggerQuery?) {
        if (trigger == null) {
            cancelQueryJobs()
            return
        }
        when (trigger.trigger) {
            SuggestionTrigger.SKILL -> {
                cancelQueryJobs(keepSkills = true)
                ensureSkillsLoaded()
            }
            SuggestionTrigger.SLASH -> {
                cancelQueryJobs(keepSkills = true)
                ensureSkillsLoaded()
            }
            SuggestionTrigger.MENTION -> handleMentionTrigger(trigger)
            SuggestionTrigger.PULL_REQUEST -> {
                cancelQueryJobs(keepPrs = true)
                refreshPullRequests(trigger.query)
            }
        }
    }

    private fun handleMentionTrigger(trigger: ActiveTriggerQuery) {
        val parsed = ComposerTriggerMenuLogic.parseMentionQuery(trigger.query)
        val needle = parsed.text.trim()
        // Check Computer Use permissions on bare `@` or `@capability` so Computer capability shows unavailable reason.
        if (parsed.kind == null || parsed.kind == MentionKind.CAPABILITY) {
            ensureComputerUsePermissionsLoaded()
        }
        when (parsed.kind) {
            null -> {
                if (needle.isEmpty()) {
                    // Bare `@` MUST NEVER fetch `@app:` CUA apps (seq 877 ground truth).
                    appFetchJob?.cancel(); appFetchJob = null
                    // A recent skill can only be offered once the list is here.
                    if (MentionPicksStore.usage().any { it.id.startsWith("skill:") }) ensureSkillsLoaded()
                    fileSearchJob?.cancel(); fileSearchJob = null
                    threadSearchJob?.cancel(); threadSearchJob = null
                    if (_liveData.value.fileSuggestions.isNotEmpty()) {
                        _liveData.update { it.copy(fileSuggestions = emptyList(), isLoadingFiles = false) }
                    }
                } else {
                    ensureSkillsLoaded()
                    refreshFiles(needle)
                    refreshThreads(needle)
                    refreshApps()
                }
            }
            MentionKind.FILE -> {
                appFetchJob?.cancel(); appFetchJob = null
                threadSearchJob?.cancel(); threadSearchJob = null
                refreshFiles(needle)
            }
            MentionKind.SKILL -> {
                fileSearchJob?.cancel(); fileSearchJob = null
                appFetchJob?.cancel(); appFetchJob = null
                threadSearchJob?.cancel(); threadSearchJob = null
                ensureSkillsLoaded()
            }
            MentionKind.APP, MentionKind.WINDOW -> {
                fileSearchJob?.cancel(); fileSearchJob = null
                threadSearchJob?.cancel(); threadSearchJob = null
                ensureComputerUsePermissionsLoaded()
                refreshApps()
            }
            MentionKind.THREAD -> {
                fileSearchJob?.cancel(); fileSearchJob = null
                appFetchJob?.cancel(); appFetchJob = null
                refreshThreads(needle)
            }
            MentionKind.BOT, MentionKind.CAPABILITY, MentionKind.TAB, MentionKind.MODEL -> {
                fileSearchJob?.cancel(); fileSearchJob = null
                appFetchJob?.cancel(); appFetchJob = null
                threadSearchJob?.cancel(); threadSearchJob = null
            }
        }
    }

    private fun cancelQueryJobs(keepSkills: Boolean = false, keepPrs: Boolean = false) {
        fileSearchJob?.cancel(); fileSearchJob = null
        appFetchJob?.cancel(); appFetchJob = null
        threadSearchJob?.cancel(); threadSearchJob = null
        if (!keepSkills) { skillsFetchJob?.cancel(); skillsFetchJob = null }
        if (!keepPrs) { prSearchJob?.cancel(); prSearchJob = null }
    }

    private fun ensureSkillsLoaded() {
        val (envId, rawTid) = resolveEnvironmentAndRawThreadId()
        val cwd = resolveThreadCwd()
        val cacheKey = "$envId\u0000$rawTid\u0000${cwd.orEmpty()}"
        val now = clockMs()
        val providerSkills = ProviderSlashCommandParser.allSkillsForEnvironment(envId, cwd)

        val cacheFresh = skillsCacheKey == cacheKey &&
            skillsCachedAtMs != Long.MIN_VALUE &&
            (now - skillsCachedAtMs) in 0L until SKILLS_CACHE_TTL_MS

        if (cacheFresh) {
            val merged = ComposerSkillZones.candidates(cachedGlobalSkills, providerSkills)
            _liveData.update { it.copy(skills = merged, isLoadingSkills = false) }
            return
        }
        if (skillsFetchJob?.isActive == true && skillsInFlightKey == cacheKey) {
            return
        }

        // Publish provider skills immediately while rescanGlobalSkills runs.
        if (providerSkills.isNotEmpty()) {
            _liveData.update { it.copy(skills = ComposerSkillZones.candidates(cachedGlobalSkills, providerSkills)) }
        }
        skillsFetchJob?.cancel()
        skillsInFlightKey = cacheKey
        _liveData.update { it.copy(isLoadingSkills = true) }
        skillsFetchJob = scope.launch {
            try {
                if (envId.isNotEmpty()) {
                    when (
                        val res = coreClient.settingsSuite.rescanGlobalSkills(
                            environmentId = envId,
                            threadId = rawTid.ifBlank { null },
                            cwd = cwd,
                            includeBuiltIn = true,
                        )
                    ) {
                        is M4CResult.Success -> {
                            skillsCacheKey = cacheKey
                            skillsCachedAtMs = clockMs()
                            cachedGlobalSkills = res.value.skills
                        }
                        is M4CResult.Failure -> {
                            // Never negative-cache transient failures for 30s.
                        }
                    }
                }
                val latestProviderSkills = ProviderSlashCommandParser.allSkillsForEnvironment(envId, cwd)
                _liveData.update {
                    it.copy(
                        skills = ComposerSkillZones.candidates(cachedGlobalSkills, latestProviderSkills),
                        isLoadingSkills = false,
                    )
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _liveData.update { it.copy(isLoadingSkills = false) }
            } finally {
                if (skillsInFlightKey == cacheKey) skillsInFlightKey = null
            }
        }
    }

    private fun ensureComputerUsePermissionsLoaded() {
        val (envId, _) = resolveEnvironmentAndRawThreadId()
        if (envId.isEmpty()) return
        val now = clockMs()
        val fresh = cuaPermCachedEnv == envId &&
            cuaPermCachedAtMs != Long.MIN_VALUE &&
            (now - cuaPermCachedAtMs) in 0L until SKILLS_CACHE_TTL_MS
        if (fresh || (cuaPermJob?.isActive == true && cuaPermInFlightEnv == envId)) return
        cuaPermJob?.cancel()
        cuaPermInFlightEnv = envId
        cuaPermJob = scope.launch {
            try {
                val res = coreClient.settingsSuite.computerUsePermissions(envId)
                if (res is M4CResult.Success) {
                    cuaPermCachedEnv = envId
                    cuaPermCachedAtMs = clockMs()
                    val reason = deriveComputerUseUnavailableReason(res.value)
                    _liveData.update { it.copy(computerUseUnavailableReason = reason) }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                // Keep existing reason on transient error.
            } finally {
                if (cuaPermInFlightEnv == envId) cuaPermInFlightEnv = null
            }
        }
    }

    private fun refreshApps() {
        val (envId, rawTid) = resolveEnvironmentAndRawThreadId()
        if (envId.isEmpty()) return
        val cacheKey = "$envId\u0000$rawTid"
        val now = clockMs()
        val fresh = appsCacheKey == cacheKey &&
            appsCachedAtMs != Long.MIN_VALUE &&
            (now - appsCachedAtMs) in 0L until SKILLS_CACHE_TTL_MS
        if (fresh || (appFetchJob?.isActive == true && appsInFlightKey == cacheKey)) return
        appFetchJob?.cancel()
        appsInFlightKey = cacheKey
        _liveData.update { it.copy(isLoadingApps = true) }
        appFetchJob = scope.launch {
            try {
                val apps = ComposerDesktopTargets.load(coreClient, envId, rawTid)
                if (apps != null) {
                    appsCacheKey = cacheKey
                    appsCachedAtMs = clockMs()
                }
                val offered = ComposerDesktopTargets.mentions(apps.orEmpty())
                _liveData.update {
                    it.copy(appSuggestions = offered.suggestions, appRecordsBySuggestionId = offered.records, isLoadingApps = false)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _liveData.update { it.copy(isLoadingApps = false) }
            } finally {
                if (appsInFlightKey == cacheKey) appsInFlightKey = null
            }
        }
    }

    private fun refreshFiles(query: String) {
        fileSearchJob?.cancel()
        fileSearchJob = null
        val trimmed = query.trim()
        if (trimmed.isEmpty()) {
            _liveData.update { it.copy(fileSuggestions = emptyList(), isLoadingFiles = false) }
            return
        }
        _liveData.update { it.copy(isLoadingFiles = true) }
        fileSearchJob = scope.launch {
            try {
                val res = runCatching { coreClient.searchFiles(threadId, trimmed, limit = 15) }.getOrNull()
                val mapped = if (res is CoreValueResult.Success) {
                    res.value.map { match ->
                        val base = match.path.substringAfterLast('/').substringAfterLast('\\').ifBlank { match.path }
                        ComposerSuggestion(
                            id = "file:${match.path}",
                            trigger = SuggestionTrigger.MENTION,
                            insertText = "${ComposerTriggerMenuLogic.serializeFileLink(match.path)} ",
                            title = base,
                            subtitle = match.path,
                        )
                    }
                } else {
                    emptyList()
                }
                _liveData.update { it.copy(fileSuggestions = mapped, isLoadingFiles = false) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _liveData.update { it.copy(isLoadingFiles = false) }
            }
        }
    }

    private fun refreshThreads(query: String) {
        threadSearchJob?.cancel()
        threadSearchJob = null
        val trimmed = query.trim()
        val (currentEnvId, currentRawTid) = resolveEnvironmentAndRawThreadId()
        val sideChatIds = excludedSideChatThreadIds()

        if (trimmed.length < 2) {
            _liveData.update { it.copy(threadSuggestions = emptyList(), threadRecordsBySuggestionId = emptyMap(), isLoadingThreads = false) }
            return
        }
        _liveData.update { it.copy(isLoadingThreads = true) }
        threadSearchJob = scope.launch {
            try {
                val hostsById = coreClient.workspace.value.hosts.associateBy { it.id }
                val envIds = buildList {
                    if (currentEnvId.isNotEmpty()) add(currentEnvId)
                    for (h in coreClient.workspace.value.hosts) {
                        if (h.isOnline && h.id !in this) add(h.id)
                    }
                }
                val res = runCatching { coreClient.searchThreadMessages(envIds, trimmed) }.getOrNull()
                val suggestions = ArrayList<ComposerSuggestion>()
                val records = LinkedHashMap<String, ComposerContextWireRecord.Thread>()
                if (res is CoreValueResult.Success) {
                    val wsThreadsByScoped = coreClient.workspace.value.threads.associateBy { it.id }
                    val seenThreadKeys = HashSet<String>()
                    res.value.forEachIndexed { idx, hit ->
                        val hitRawTid = HostScopedThreadId.parse(hit.threadId).threadId.trim()
                        val hitEnv = hit.environmentId.trim().ifEmpty { currentEnvId }
                        val scopedKey = HostScopedThreadId.format(hitEnv, hitRawTid)
                        if (hitRawTid.isEmpty() || hitRawTid == currentRawTid || scopedKey == threadId) return@forEachIndexed
                        if (scopedKey in sideChatIds || hitRawTid in sideChatIds) return@forEachIndexed
                        if (!seenThreadKeys.add("$hitEnv::$hitRawTid")) return@forEachIndexed

                        val summary = wsThreadsByScoped[scopedKey]
                        val title = summary?.title?.takeIf { it.isNotBlank() }
                            ?: hit.snippet.lineSequence().firstOrNull()?.trim()?.takeIf { it.isNotBlank() }
                            ?: hitRawTid
                        val isRemote = currentEnvId.isNotEmpty() && hitEnv.isNotEmpty() && hitEnv != currentEnvId
                        val hostName = hostsById[hitEnv]?.name?.takeIf { it.isNotBlank() } ?: hitEnv
                        val suggestionId = "thread:$scopedKey"
                        records[suggestionId] = ComposerContextWireRecord.Thread(
                            mentionId = ComposerContextWireCodec.safeMentionId("thr", hitRawTid, index = idx),
                            threadId = hitRawTid,
                            title = title,
                            machine = if (isRemote) ComposerMachineRef(hitEnv, hostName) else null,
                        )
                        suggestions.add(
                            ComposerSuggestion(
                                id = suggestionId,
                                trigger = SuggestionTrigger.MENTION,
                                insertText = ComposerContextWireCodec.formatThreadMention(
                                    title = title,
                                    rawThreadId = hitRawTid,
                                    remoteHostNodeId = if (isRemote) hitEnv else null,
                                ),
                                title = title,
                                subtitle = summary?.projectName?.ifBlank { hostName } ?: hostName,
                            ),
                        )
                    }
                }
                _liveData.update {
                    it.copy(
                        threadSuggestions = suggestions,
                        threadRecordsBySuggestionId = records,
                        isLoadingThreads = false,
                    )
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _liveData.update { it.copy(isLoadingThreads = false) }
            }
        }
    }

    private fun refreshPullRequests(query: String) {
        prSearchJob?.cancel()
        prSearchJob = null
        val (envId, rawTid) = resolveEnvironmentAndRawThreadId()
        if (envId.isEmpty()) return
        val trimmed = query.trim()
        _liveData.update { it.copy(isLoadingPullRequests = true) }
        prSearchJob = scope.launch {
            try {
                val out = LinkedHashMap<String, ComposerSuggestion>()
                val linked = runCatching { coreClient.loadThreadPullRequests(envId, rawTid) }.getOrNull()
                if (linked is CoreValueResult.Success) {
                    for (link in linked.value) {
                        val title = link.snapshot?.title?.takeIf { it.isNotBlank() } ?: "${link.repository}#${link.number}"
                        val stateLabel = when {
                            link.snapshot?.isDraft == true -> "Draft"
                            link.snapshot != null -> link.snapshot.state.name.lowercase(Locale.ROOT)
                            else -> "linked"
                        }
                        val key = "pr:${link.repository}:${link.number}"
                        out[key] = ComposerSuggestion(
                            id = key,
                            trigger = SuggestionTrigger.PULL_REQUEST,
                            insertText = "#${link.number} ",
                            title = "#${link.number} $title",
                            subtitle = "$stateLabel · ${link.repository}",
                        )
                    }
                }
                val listRes = runCatching {
                    coreClient.listPullRequests(
                        environmentId = envId,
                        input = PullRequestListInput(
                            state = PullRequestListState.OPEN,
                            limit = 20,
                            query = trimmed.ifEmpty { null },
                        ),
                    )
                }.getOrNull()
                if (listRes is CoreValueResult.Success) {
                    for (entry in listRes.value.entries) {
                        val stateLabel = if (entry.isDraft) "Draft" else entry.state.name.lowercase(Locale.ROOT)
                        val key = "pr:${entry.repository}:${entry.number}"
                        out.putIfAbsent(
                            key,
                            ComposerSuggestion(
                                id = key,
                                trigger = SuggestionTrigger.PULL_REQUEST,
                                insertText = entry.url.trim().takeIf { it.isNotEmpty() }?.let { "[#${entry.number}]($it) " } ?: "#${entry.number} ",
                                title = "#${entry.number} ${entry.title}",
                                subtitle = "$stateLabel · ${entry.repository}",
                            ),
                        )
                    }
                }
                _liveData.update { it.copy(pullRequestSuggestions = out.values.toList(), isLoadingPullRequests = false) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                _liveData.update { it.copy(isLoadingPullRequests = false) }
            }
        }
    }

    companion object {
        const val SKILLS_CACHE_TTL_MS: Long = 30_000L
        private val SIDE_CHAT_COMMAND_REGEX = Regex("^/(side|btw)(?:\\s+([\\s\\S]*))?$", RegexOption.IGNORE_CASE)

        fun parseSideChatSendCommand(text: String, isSideChat: Boolean): SideChatSendCommand? {
            if (isSideChat) return null
            val match = SIDE_CHAT_COMMAND_REGEX.matchEntire(text.trim()) ?: return null
            val alias = match.groupValues[1].lowercase(Locale.ROOT)
            val prompt = match.groupValues.getOrNull(2)?.trim()?.takeIf { it.isNotEmpty() }
            return SideChatSendCommand(alias = alias, prompt = prompt)
        }

        fun deriveComputerUseUnavailableReason(perms: ComputerUsePermissionsResult): String? {
            val state = perms.state.trim().lowercase(Locale.ROOT)
            if (state.isEmpty() || state == "granted" || state == "ready" || state == "ok") return null
            perms.nextStep?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
            return when (state) {
                "unsupported" -> "Computer use is not supported on this host."
                "disabled" -> "Computer use is disabled on this host."
                else -> "Computer use permissions required in Settings > Computer."
            }
        }
    }
}
