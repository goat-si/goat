package si.goat.mobile.features.threads.newtask

import si.goat.mobile.features.threads.detail.toSkillRow
import si.goat.mobile.features.threads.detail.buildMentionPopoverState
import si.goat.mobile.features.threads.detail.DesktopTarget
import si.goat.mobile.features.threads.detail.ComposerMentionPool
import si.goat.mobile.features.threads.detail.ComposerDesktopTargets
import si.goat.mobile.features.threads.agents.ComposerSkillZones
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.settings.LiveSettingsSuiteParsers
import si.goat.mobile.features.settings.parseGlobalSkills
import si.goat.mobile.core.ffi.RustSkillContext
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.threads.agents.TriggerCandidate
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import org.json.JSONObject
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.features.threads.detail.ComposerContextWire
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.ComposerMachineRef
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.agents.ComposerTrigger
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.features.threads.agents.ComposerTriggerDetector
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.features.threads.detail.ActiveTriggerQuery
import si.goat.mobile.features.threads.detail.ComposerPopoverIcon
import si.goat.mobile.features.threads.detail.ComposerPopoverRow
import si.goat.mobile.features.threads.detail.ComposerPopoverSection
import si.goat.mobile.features.threads.detail.ComposerPopoverState
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceInputBar
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Pure trigger detection, 30s TTL skill/CUA/file/thread fetching, popover ranking, and dictation
 * wiring for [NewTaskDraftComposerBar] (`W5-P0-9`).
 */
internal object NewTaskTriggerSupport {
    private const val SKILL_CACHE_TTL_MS = 30_000L

    data class ThreadCandidate(
        val environmentId: String,
        val threadId: String,
        val title: String,
        val machineName: String? = null,
    )

    data class PullRequestOption(
        val number: Int,
        val title: String,
        val repository: String,
        val status: String,
    )

    private data class CachedSkills(
        val loadedAtMs: Long,
        val skills: List<TriggerCandidate>,
    )

    private val skillCache = ConcurrentHashMap<String, CachedSkills>()

    fun detectTrigger(text: String, cursor: Int): ComposerTrigger? =
        ComposerTriggerDetector.detect(text, cursor)

    /** Null for the connected computer, and for a fleet computer whose id is not valid: that request must not go out, or the wrong computer answers. */
    private fun buildFleetMachineRef(
        coreClient: GoatCoreClient,
        environmentId: String,
        isFleetTarget: Boolean,
    ): JSONObject? {
        if (!isFleetTarget) return null
        val nodeId = environmentId.trim()
        if (!MobileWireFfi.isValidHostEnvironmentId(nodeId)) return null
        val label = coreClient.newTaskCatalog.value.environment(nodeId)?.label?.trim()
            ?.takeIf { it.isNotEmpty() }
            ?: coreClient.workspace.value.hosts.firstOrNull { it.id == nodeId }?.name?.trim()?.takeIf { it.isNotEmpty() }
            ?: nodeId
        return JSONObject().put("nodeId", nodeId).put("name", label)
    }

    suspend fun loadSkillsCached(
        coreClient: GoatCoreClient,
        environmentId: String,
        cwd: String?,
        uploadEnvironmentId: String = environmentId,
        isFleetTarget: Boolean = false,
        nowMs: Long = System.currentTimeMillis(),
    ): List<TriggerCandidate> {
        val key = "${environmentId.trim()}|${cwd.orEmpty().trim()}|$isFleetTarget"
        skillCache[key]?.takeIf { nowMs - it.loadedAtMs < SKILL_CACHE_TTL_MS }?.let { return it.skills }
        val loaded = if (isFleetTarget && coreClient is LiveViewHostRpc) {
            val machine = buildFleetMachineRef(coreClient, environmentId, true) ?: return emptyList()
            val params = JSONObject().put("includeBuiltIn", true).put("machine", machine)
            val res = runCatching {
                coreClient.performLiveViewRpc(uploadEnvironmentId, "rescan_global_skills", params, "crq-${UUID.randomUUID()}")
            }.getOrNull() as? CoreValueResult.Success
            res?.let { ComposerSkillZones.candidates(LiveSettingsSuiteParsers.parseGlobalSkills(it.value).skills) }.orEmpty()
        } else {
            val res = runCatching {
                coreClient.settingsSuite.rescanGlobalSkills(
                    environmentId = uploadEnvironmentId,
                    threadId = null,
                    cwd = cwd?.takeIf { it.isNotBlank() },
                    includeBuiltIn = true,
                )
            }.getOrNull()
            when (res) {
                is M4CResult.Success -> ComposerSkillZones.candidates(res.value.skills)
                else -> emptyList()
            }
        }
        if (loaded.isNotEmpty()) {
            skillCache[key] = CachedSkills(nowMs, loaded)
        }
        return loaded
    }

    suspend fun searchWorkspaceEntries(
        coreClient: GoatCoreClient,
        environmentId: String,
        uploadEnvironmentId: String,
        isFleetTarget: Boolean,
        draftCwd: String?,
        query: String,
        limit: Int = 20,
    ): List<String> {
        val cleanCwd = draftCwd?.trim()?.takeIf { it.isNotEmpty() && it != "." } ?: return emptyList()
        val rpc = coreClient as? LiveViewHostRpc
        if (rpc != null) {
            val machine = buildFleetMachineRef(coreClient, environmentId, isFleetTarget)
            if (isFleetTarget && machine == null) return emptyList()
            val params = JSONObject().apply {
                put(
                    "input",
                    JSONObject()
                        .put("cwd", cleanCwd)
                        .put("query", query.trim().take(256))
                        .put("limit", limit.coerceIn(1, 200)),
                )
                machine?.let { put("machine", it) }
            }
            val res = runCatching {
                rpc.performLiveViewRpc(uploadEnvironmentId, "workspace_search_entries", params, "crq-${UUID.randomUUID()}")
            }.getOrNull() as? CoreValueResult.Success ?: return emptyList()
            val root = runCatching { JSONObject(res.value) }.getOrNull() ?: return emptyList()
            val container = root.optJSONObject("workspaceSearchEntries") ?: root
            val arr = container.optJSONArray("entries") ?: container.optJSONArray("matches") ?: return emptyList()
            return buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val path = obj.optString("path", "").trim()
                    if (path.isNotEmpty()) add(path)
                }
            }.distinct()
        }
        val res = runCatching { coreClient.searchFiles(null, query, limit) }.getOrNull()
        return if (res is CoreValueResult.Success) res.value.map { it.path }.distinct() else emptyList()
    }

    suspend fun fetchComputerUseUnavailableReason(
        coreClient: GoatCoreClient,
        environmentId: String,
        uploadEnvironmentId: String = environmentId,
        isFleetTarget: Boolean = false,
    ): String? {
        val rpc = coreClient as? LiveViewHostRpc ?: return null
        val machine = buildFleetMachineRef(coreClient, environmentId, isFleetTarget)
        if (isFleetTarget && machine == null) return null
        val params = JSONObject().apply { machine?.let { put("machine", it) } }
        val res = runCatching {
            rpc.performLiveViewRpc(uploadEnvironmentId, "computer_use_permissions", params, null)
        }.getOrNull() as? CoreValueResult.Success ?: return null
        val root = runCatching { JSONObject(res.value) }.getOrNull() ?: return null
        val perms = root.optJSONObject("computerUsePermissions") ?: root
        val state = perms.optString("state", "").trim().lowercase(Locale.ROOT)
        if (state.isEmpty() || state == "ready" || state == "granted" || state == "allowed") return null
        return perms.optString("nextStep", "").trim().ifEmpty {
            "Computer use permissions are not ready on this machine."
        }
    }

    /**
     * Fetches CUA desktop apps when the user types after `@` or drills into `@app:` or `@window:` (never on bare `@`).
     * Rust `ClientFrame::ListDesktopApps` (`closed_list_desktop_apps`, `additionalProperties = false`)
     * is local-host-only and has no `machine` field, so fleet remote targets return empty without
     * issuing a frame or leaking hub apps as remote apps.
     */
    suspend fun fetchDesktopApps(
        coreClient: GoatCoreClient,
        environmentId: String,
        uploadEnvironmentId: String = environmentId,
        isFleetTarget: Boolean = false,
    ): List<DesktopTarget> {
        if (isFleetTarget) return emptyList()
        val rpc = coreClient as? LiveViewHostRpc ?: return emptyList()
        val res = runCatching {
            rpc.performLiveViewRpc(uploadEnvironmentId, "list_desktop_apps", JSONObject(), null)
        }.getOrNull() as? CoreValueResult.Success ?: return emptyList()
        return ComposerDesktopTargets.parse(res.value)
    }

    suspend fun searchThreadsForMention(
        coreClient: GoatCoreClient,
        environmentId: String,
        query: String,
    ): List<ThreadCandidate> {
        val workspace = coreClient.workspace.value
        val hostsById = workspace.hosts.associateBy { it.id }
        val localCandidates = workspace.threads
            .filterNot { it.isArchived }
            .map { summary ->
                val parsed = HostScopedThreadId.parse(summary.id, summary.environmentId)
                val env = parsed.environmentId.ifBlank { environmentId }
                ThreadCandidate(
                    environmentId = env,
                    threadId = parsed.threadId,
                    title = summary.title.ifBlank { parsed.threadId },
                    machineName = hostsById[env]?.name?.takeIf { env != environmentId },
                )
            }
        val cleanQuery = query.trim()
        if (cleanQuery.length < 2) return localCandidates.take(20)
        val remoteHits = when (val res = runCatching { coreClient.searchThreadMessages(listOf(environmentId), cleanQuery) }.getOrNull()) {
            is CoreValueResult.Success -> res.value.map { hit ->
                val parsed = HostScopedThreadId.parse(hit.threadId, hit.environmentId)
                val env = parsed.environmentId.ifBlank { environmentId }
                ThreadCandidate(
                    environmentId = env,
                    threadId = parsed.threadId,
                    title = workspace.threads.firstOrNull {
                        HostScopedThreadId.parse(it.id, it.environmentId).threadId == parsed.threadId
                    }?.title?.takeIf { it.isNotBlank() } ?: hit.snippet.lines().firstOrNull()?.take(80).orEmpty().ifBlank { parsed.threadId },
                    machineName = hostsById[env]?.name?.takeIf { env != environmentId },
                )
            }
            else -> emptyList()
        }
        return (remoteHits + localCandidates).distinctBy { it.environmentId to it.threadId }.take(20)
    }

    /** Open pull requests of the draft's own project; the host searches by number, title or branch. */
    suspend fun searchPullRequests(
        coreClient: GoatCoreClient,
        environmentId: String,
        draftCwd: String?,
        query: String,
    ): List<PullRequestOption> {
        val cwd = draftCwd?.trim()?.takeIf { it.isNotEmpty() && it != "." } ?: return emptyList()
        val input = PullRequestListInput(
            state = PullRequestListState.OPEN,
            projectId = cwd,
            limit = 20,
            query = query.trim().ifEmpty { null },
        )
        val result = try {
            coreClient.listPullRequests(environmentId, input)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            return emptyList()
        }
        if (result !is CoreValueResult.Success) return emptyList()
        return result.value.entries.map { entry ->
            PullRequestOption(
                number = entry.number,
                title = entry.title,
                repository = entry.repository,
                status = if (entry.isDraft) "Draft" else entry.state.name.lowercase(Locale.ROOT),
            )
        }.distinctBy { it.repository to it.number }
    }

    fun buildPopoverState(
        trigger: ComposerTrigger?,
        skills: List<TriggerCandidate>,
        files: List<String>,
        apps: List<DesktopTarget>,
        threads: List<ThreadCandidate>,
        computerUseUnavailableReason: String?,
        offersPlanMode: Boolean,
        loading: Boolean = false,
        pullRequests: List<PullRequestOption> = emptyList(),
        providerCommands: List<ProviderSlashCommand> = emptyList(),
        providerDriver: String? = null,
        place: RustSkillContext = RustSkillContext(providerDriver),
        recentIds: List<String> = emptyList(),
    ): ComposerPopoverState? {
        if (trigger == null) return null
        val activeQuery = ActiveTriggerQuery(
            trigger = when (trigger.kind) {
                ComposerTriggerKind.SKILL -> SuggestionTrigger.SKILL
                ComposerTriggerKind.PATH -> SuggestionTrigger.MENTION
                ComposerTriggerKind.SLASH_COMMAND -> SuggestionTrigger.SLASH
                ComposerTriggerKind.PULL_REQUEST -> SuggestionTrigger.PULL_REQUEST
            },
            query = trigger.query,
            startIndex = trigger.rangeStart,
        )
        return when (trigger.kind) {
            ComposerTriggerKind.SKILL -> buildSkillPopover(activeQuery, trigger.query, skills, loading, place)
            ComposerTriggerKind.SLASH_COMMAND -> buildSlashPopover(activeQuery, trigger, skills, offersPlanMode, providerCommands, providerDriver, place)
            ComposerTriggerKind.PATH -> buildMentionPopoverState(
                activeQuery,
                ComposerMentionPool(
                    suggestions = files.map(::fileSuggestion) + ComposerDesktopTargets.mentions(apps).suggestions + threads.map(::threadSuggestion),
                    skills = skills,
                    computerUseUnavailableReason = computerUseUnavailableReason,
                    isLoading = loading,
                    place = place,
                    recentIds = recentIds,
                ),
            ).withPlainRows()
            ComposerTriggerKind.PULL_REQUEST -> buildPullRequestPopover(activeQuery, trigger.query, pullRequests, loading)
        }
    }

    fun buildContextRecordForSelection(
        row: ComposerPopoverRow,
        apps: List<DesktopTarget>,
        threads: List<ThreadCandidate>,
    ): ComposerContextWireRecord? = when {
        row.id.startsWith("app:") -> {
            val bundleId = row.id.removePrefix("app:")
            val app = apps.firstOrNull { it.bundleId == bundleId }
            ComposerContextWireRecord.App(
                mentionId = ComposerContextWire.mentionId("app", bundleId),
                appBundleId = bundleId,
                name = app?.name ?: row.title,
            )
        }
        row.id.startsWith("thread:") -> {
            val tid = row.id.removePrefix("thread:")
            val thread = threads.firstOrNull { it.threadId == tid }
            val environmentId = thread?.environmentId.orEmpty()
            ComposerContextWireRecord.Thread(
                mentionId = ComposerContextWire.mentionId("thr", tid),
                threadId = tid,
                title = thread?.title ?: row.title,
                machine = thread?.machineName?.takeIf { MobileWireFfi.isValidHostEnvironmentId(environmentId) }?.let { ComposerMachineRef(environmentId, it) },
            )
        }
        else -> null
    }

    private fun buildPullRequestPopover(
        activeQuery: ActiveTriggerQuery,
        query: String,
        pullRequests: List<PullRequestOption>,
        loading: Boolean,
    ): ComposerPopoverState {
        val rows = pullRequests.map { pr ->
            ComposerPopoverRow(
                id = "pr:${pr.repository}:${pr.number}",
                title = "#${pr.number} ${pr.title}",
                description = "${pr.status} · ${pr.repository}",
                insertText = "#${pr.number}",
                icon = ComposerPopoverIcon.THREAD,
            )
        }
        return ComposerPopoverState(
            trigger = activeQuery,
            sections = if (rows.isEmpty()) emptyList() else listOf(ComposerPopoverSection("Pull requests", rows)),
            emptyMessage = if (rows.isEmpty()) ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PULL_REQUEST, query, loading) else null,
        )
    }

    /** The menu of a new thread adds the space after what it inserts. */
    private fun ComposerPopoverState.withPlainRows() =
        copy(sections = sections.map { section -> section.copy(rows = section.rows.map { it.copy(insertText = it.insertText.trimEnd()) }) })

    private fun fileSuggestion(path: String) = ComposerSuggestion(
        id = "file:$path",
        trigger = SuggestionTrigger.MENTION,
        insertText = ComposerTriggerMenuLogic.serializeFileLink(path),
        title = path.substringAfterLast('/').substringAfterLast('\\'),
        subtitle = path,
    )

    private fun threadSuggestion(thread: ThreadCandidate) = ComposerSuggestion(
        id = "thread:${thread.threadId}",
        trigger = SuggestionTrigger.MENTION,
        insertText = "[${thread.title.replace("[", "&#91;").replace("]", "&#93;")}](goat-thread://v1/${thread.threadId})",
        title = thread.title,
        subtitle = thread.machineName?.let { "Thread · $it" } ?: "Thread",
    )

    private fun buildSkillPopover(
        activeQuery: ActiveTriggerQuery,
        query: String,
        skills: List<TriggerCandidate>,
        loading: Boolean,
        place: RustSkillContext,
    ): ComposerPopoverState {
        val sections = ComposerSkillZones.sections(query, skills, place).map { section ->
            ComposerPopoverSection(section.label, section.rows.map { row -> row.toSkillRow().copy(title = "$${row.title}") })
        }
        return ComposerPopoverState(
            trigger = activeQuery,
            sections = sections,
            emptyMessage = if (sections.isEmpty()) ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SKILL, query, loading) else null,
        ).withPlainRows()
    }

    private fun buildSlashPopover(
        activeQuery: ActiveTriggerQuery,
        trigger: ComposerTrigger,
        skills: List<TriggerCandidate>,
        offersPlanMode: Boolean,
        providerCommands: List<ProviderSlashCommand>,
        providerDriver: String?,
        place: RustSkillContext,
    ): ComposerPopoverState {
        val context = SlashCommandContext(
            atMessageStart = trigger.rangeStart == 0,
            offersBoard = false,
            offersPlanMode = offersPlanMode,
            offersFork = false,
            offersClear = false,
            offersSideChat = false,
            providerCommands = providerCommands,
        )
        val sections = ComposerTriggerMenuLogic.slashCommands(
            trigger.query,
            context,
            skills = skills,
            hasCompactableConversation = false,
            hasThread = false,
            providerDriver = providerDriver,
            place = place,
        ).map { section ->
            val rows = section.rows.filterNot { it.action == ComposerTriggerAction.OPEN_STATUS }.map { row ->
                if (section.label != "Commands") return@map row.toSkillRow()
                ComposerPopoverRow(
                    id = row.id,
                    title = row.title,
                    description = row.description.orEmpty(),
                    insertText = row.insertText.ifBlank { row.title },
                    icon = ComposerPopoverIcon.TERMINAL,
                    action = row.action,
                )
            }
            ComposerPopoverSection(section.label, rows)
        }.filter { it.rows.isNotEmpty() }
        return ComposerPopoverState(
            trigger = activeQuery,
            sections = sections,
            emptyMessage = if (sections.isEmpty()) ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SLASH_COMMAND, trigger.query, false) else null,
        ).withPlainRows()
    }
}

internal class NewTaskVoiceDraftBinding(
    private val ownerKey: String,
) : VoiceDraftBinding {
    private var currentText: String = ""
    private var caret: Int = 0
    private var currentOnChange: (text: String, caret: Int) -> Unit = { _, _ -> }
    private var revision: Long = 0L

    fun sync(text: String, caret: Int, onChange: (text: String, caret: Int) -> Unit) {
        if (text != currentText) {
            currentText = text
            revision += 1L
        }
        this.caret = caret.coerceIn(0, text.length)
        currentOnChange = onChange
    }

    override fun capture(): VoiceDraftSnapshot = VoiceDraftSnapshot(ownerKey, currentText, caret, caret, revision)

    override fun commit(text: String, caret: Int) {
        currentText = text
        this.caret = caret.coerceIn(0, text.length)
        revision += 1L
        currentOnChange(text, this.caret)
    }
}

internal fun newTaskDictationOwnerKey(requestId: String): String = "newtask:$requestId"

@Composable
internal fun isNewTaskDictationActive(requestId: String): Boolean {
    val snapshot by LocalGlobalVoiceInputRegistry.current.snapshot.collectAsStateWithLifecycle()
    return snapshot.ownerKey == newTaskDictationOwnerKey(requestId) && snapshot.state.phase != VoicePhase.IDLE
}

@Composable
internal fun NewTaskDictationControl(
    requestId: String,
    transcriber: VoiceTranscriber,
    draftText: String,
    disabled: Boolean,
    /** Where the spoken words go in. */
    caret: Int,
    onDraftChange: (text: String, caret: Int) -> Unit,
    onSend: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val ownerKey = newTaskDictationOwnerKey(requestId)
    val binding = remember(ownerKey) { NewTaskVoiceDraftBinding(ownerKey) }
    binding.sync(draftText, caret, onDraftChange)
    VoiceInputBar(
        ownerKey = ownerKey,
        draft = binding,
        onSend = onSend,
        showIdleSend = false,
        transcriber = transcriber,
        label = tr("New thread"),
        disabled = disabled,
        isFocused = true,
        unregisterDraftOnDispose = true,
        registry = LocalGlobalVoiceInputRegistry.current,
        embedded = true,
        modifier = modifier,
    )
}
