package si.goat.mobile.features.threads.newtask

import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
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
import si.goat.mobile.core.auth.NewTaskContextWireCodec
import si.goat.mobile.core.auth.NewTaskContextWireRecord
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
import si.goat.mobile.features.threads.agents.MentionKind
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

/**
 * Pure trigger detection, 30s TTL skill/CUA/file/thread fetching, popover ranking, and dictation
 * wiring for [NewTaskDraftComposerBar] (`W5-P0-9`).
 */
object NewTaskTriggerSupport {
    private const val SKILL_CACHE_TTL_MS = 30_000L

    data class SkillCandidate(
        val name: String,
        val description: String = "",
    )

    data class AppCandidate(
        val name: String,
        val bundleId: String,
    )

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
        val skills: List<SkillCandidate>,
    )

    private val skillCache = ConcurrentHashMap<String, CachedSkills>()

    fun detectTrigger(text: String, cursor: Int): ComposerTrigger? =
        ComposerTriggerDetector.detect(text, cursor)

    fun caretAfterEdit(previous: String, next: String): Int {
        var start = 0
        while (start < previous.length && start < next.length && previous[start] == next[start]) start += 1
        var fromEnd = 0
        while (
            fromEnd < previous.length - start &&
            fromEnd < next.length - start &&
            previous[previous.length - 1 - fromEnd] == next[next.length - 1 - fromEnd]
        ) {
            fromEnd += 1
        }
        return (next.length - fromEnd).coerceIn(0, next.length)
    }

    private fun buildFleetMachineRef(
        coreClient: GoatCoreClient,
        environmentId: String,
        isFleetTarget: Boolean,
    ): JSONObject? {
        if (!isFleetTarget) return null
        val nodeId = environmentId.trim()
        if (!NewTaskContextWireCodec.isValidMachineNodeId(nodeId)) return null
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
    ): List<SkillCandidate> {
        val key = "${environmentId.trim()}|${cwd.orEmpty().trim()}|$isFleetTarget"
        skillCache[key]?.takeIf { nowMs - it.loadedAtMs < SKILL_CACHE_TTL_MS }?.let { return it.skills }
        val loaded = if (isFleetTarget && coreClient is LiveViewHostRpc) {
            val machineRef = buildFleetMachineRef(coreClient, environmentId, true)
            val params = JSONObject().put("includeBuiltIn", true).apply {
                machineRef?.let { put("machine", it) }
            }
            val res = runCatching {
                coreClient.performLiveViewRpc(uploadEnvironmentId, "rescan_global_skills", params, "crq-${UUID.randomUUID()}")
            }.getOrNull() as? CoreValueResult.Success
            parseGlobalSkillsJson(res?.value.orEmpty())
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
                is M4CResult.Success -> res.value.skills
                    .distinctBy { it.name.lowercase(Locale.ROOT) }
                    .map { SkillCandidate(name = it.name, description = it.description.orEmpty()) }
                else -> emptyList()
            }
        }
        if (loaded.isNotEmpty()) {
            skillCache[key] = CachedSkills(nowMs, loaded)
        }
        return loaded
    }

    private fun parseGlobalSkillsJson(raw: String): List<SkillCandidate> {
        if (raw.isBlank()) return emptyList()
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return emptyList()
        val arr = (root.optJSONObject("globalSkills") ?: root).optJSONArray("skills") ?: return emptyList()
        val seen = HashSet<String>()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val name = obj.optString("name", "").trim()
                if (name.isEmpty() || !seen.add(name.lowercase(Locale.ROOT))) continue
                add(SkillCandidate(name = name, description = obj.optString("description", "").trim()))
            }
        }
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
            val params = JSONObject().apply {
                put(
                    "input",
                    JSONObject()
                        .put("cwd", cleanCwd)
                        .put("query", query.trim().take(256))
                        .put("limit", limit.coerceIn(1, 200)),
                )
                buildFleetMachineRef(coreClient, environmentId, isFleetTarget)?.let { put("machine", it) }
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
        val params = JSONObject().apply {
            buildFleetMachineRef(coreClient, environmentId, isFleetTarget)?.let { put("machine", it) }
        }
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
     * Fetches CUA desktop apps ONLY when the user drills into `@app:` (never on bare `@`).
     * Rust `ClientFrame::ListDesktopApps` (`closed_list_desktop_apps`, `additionalProperties = false`)
     * is local-host-only and has no `machine` field, so fleet remote targets return empty without
     * issuing a frame or leaking hub apps as remote apps.
     */
    suspend fun fetchDesktopApps(
        coreClient: GoatCoreClient,
        environmentId: String,
        uploadEnvironmentId: String = environmentId,
        isFleetTarget: Boolean = false,
    ): List<AppCandidate> {
        if (isFleetTarget) return emptyList()
        val rpc = coreClient as? LiveViewHostRpc ?: return emptyList()
        val res = runCatching {
            rpc.performLiveViewRpc(uploadEnvironmentId, "list_desktop_apps", JSONObject(), null)
        }.getOrNull() as? CoreValueResult.Success ?: return emptyList()
        val root = runCatching { JSONObject(res.value) }.getOrNull() ?: return emptyList()
        val container = root.optJSONObject("desktopApps") ?: root
        val arr = container.optJSONArray("apps") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val name = obj.optString("name", obj.optString("app", "")).trim()
                val bundleId = obj.optString("bundleId", obj.optString("appBundleId", name)).trim()
                if (name.isNotEmpty() && bundleId.isNotEmpty()) {
                    add(AppCandidate(name = name, bundleId = bundleId))
                }
            }
        }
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
        skills: List<SkillCandidate>,
        files: List<String>,
        apps: List<AppCandidate>,
        threads: List<ThreadCandidate>,
        computerUseUnavailableReason: String?,
        offersPlanMode: Boolean,
        loading: Boolean = false,
        pullRequests: List<PullRequestOption> = emptyList(),
        providerCommands: List<ProviderSlashCommand> = emptyList(),
        providerDriver: String? = null,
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
            ComposerTriggerKind.SKILL -> buildSkillPopover(activeQuery, trigger.query, skills, loading)
            ComposerTriggerKind.SLASH_COMMAND -> buildSlashPopover(activeQuery, trigger, skills, offersPlanMode, providerCommands, providerDriver)
            ComposerTriggerKind.PATH -> buildMentionPopover(
                activeQuery = activeQuery,
                rawQuery = trigger.query,
                skills = skills,
                files = files,
                apps = apps,
                threads = threads,
                computerUseUnavailableReason = computerUseUnavailableReason,
                loading = loading,
            )
            ComposerTriggerKind.PULL_REQUEST -> buildPullRequestPopover(activeQuery, trigger.query, pullRequests, loading)
        }
    }

    fun buildContextRecordForSelection(
        row: ComposerPopoverRow,
        apps: List<AppCandidate>,
        threads: List<ThreadCandidate>,
    ): NewTaskContextWireRecord? = when {
        row.id.startsWith("app:") -> {
            val bundleId = row.id.removePrefix("app:")
            val app = apps.firstOrNull { it.bundleId == bundleId }
            NewTaskContextWireRecord.App(
                mentionId = NewTaskContextWireCodec.sanitizeMentionId("app_$bundleId"),
                appBundleId = bundleId,
                name = app?.name ?: row.title,
            )
        }
        row.id.startsWith("thread:") -> {
            val tid = row.id.removePrefix("thread:")
            val thread = threads.firstOrNull { it.threadId == tid }
            val remoteNodeId = thread?.machineName?.let { thread.environmentId }
                ?.takeIf { NewTaskContextWireCodec.isValidMachineNodeId(it) }
            NewTaskContextWireRecord.Thread(
                mentionId = NewTaskContextWireCodec.sanitizeMentionId("thr_$tid"),
                threadId = tid,
                title = thread?.title ?: row.title,
                machineNodeId = remoteNodeId,
                machineName = if (remoteNodeId != null) thread?.machineName else null,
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

    private fun buildSkillPopover(
        activeQuery: ActiveTriggerQuery,
        query: String,
        skills: List<SkillCandidate>,
        loading: Boolean,
    ): ComposerPopoverState {
        val needle = query.trim().lowercase(Locale.ROOT)
        val rows = skills
            .filter { needle.isEmpty() || it.name.lowercase(Locale.ROOT).contains(needle) || it.description.lowercase(Locale.ROOT).contains(needle) }
            .take(15)
            .map { skill ->
                ComposerPopoverRow(
                    id = "skill:${skill.name}",
                    title = "\$${skill.name}",
                    description = skill.description,
                    insertText = "\$${skill.name}",
                    icon = ComposerPopoverIcon.SKILL,
                )
            }
        return ComposerPopoverState(
            trigger = activeQuery,
            sections = if (rows.isEmpty()) emptyList() else listOf(ComposerPopoverSection("Skills", rows)),
            emptyMessage = if (rows.isEmpty()) ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SKILL, query, loading) else null,
        )
    }

    private fun buildSlashPopover(
        activeQuery: ActiveTriggerQuery,
        trigger: ComposerTrigger,
        skills: List<SkillCandidate>,
        offersPlanMode: Boolean,
        providerCommands: List<ProviderSlashCommand>,
        providerDriver: String?,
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
        val commandRows = ComposerTriggerMenuLogic.slashCommands(
            trigger.query,
            context,
            hasCompactableConversation = false,
            hasThread = false,
            providerDriver = providerDriver,
        )
            .flatMap { it.rows }
            .filterNot { it.action == ComposerTriggerAction.OPEN_STATUS }
            .map { row ->
                ComposerPopoverRow(
                    id = row.id,
                    title = row.title,
                    description = row.description.orEmpty(),
                    insertText = row.insertText.trimEnd().ifEmpty { row.title },
                    icon = ComposerPopoverIcon.TERMINAL,
                    action = row.action,
                )
            }
        val needle = trigger.query.trimStart('/').trim().lowercase(Locale.ROOT)
        val skillRows = skills
            .filter {
                needle.isEmpty() ||
                    "skill:${it.name}".lowercase(Locale.ROOT).contains(needle) ||
                    it.name.lowercase(Locale.ROOT).contains(needle)
            }
            .take(10)
            .map { skill ->
                ComposerPopoverRow(
                    id = "slash-skill:${skill.name}",
                    title = "/skill:${skill.name}",
                    description = skill.description,
                    insertText = "\$${skill.name}",
                    icon = ComposerPopoverIcon.SKILL,
                )
            }
        val allRows = commandRows + skillRows
        return ComposerPopoverState(
            trigger = activeQuery,
            sections = if (allRows.isEmpty()) emptyList() else listOf(ComposerPopoverSection("Commands", allRows)),
            emptyMessage = if (allRows.isEmpty()) ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.SLASH_COMMAND, trigger.query, false) else null,
        )
    }

    private fun buildMentionPopover(
        activeQuery: ActiveTriggerQuery,
        rawQuery: String,
        skills: List<SkillCandidate>,
        files: List<String>,
        apps: List<AppCandidate>,
        threads: List<ThreadCandidate>,
        computerUseUnavailableReason: String?,
        loading: Boolean,
    ): ComposerPopoverState {
        val capabilities = listOf(
            ComposerPopoverRow(
                id = "capability:computer",
                title = "Computer",
                description = computerUseUnavailableReason?.takeIf { it.isNotBlank() }
                    ?: "See and operate apps on the connected computer for this turn",
                insertText = "[@Computer](capability:computer-use)",
                icon = ComposerPopoverIcon.COMPUTER,
                inactive = !computerUseUnavailableReason.isNullOrBlank(),
            ),
            ComposerPopoverRow(
                id = "capability:browser",
                title = "Browser",
                description = "Use the built-in browser for this turn",
                insertText = "[@Browser](capability:browser)",
                icon = ComposerPopoverIcon.BROWSER,
            ),
            ComposerPopoverRow(
                id = "capability:phone",
                title = "Phone",
                description = "See and operate a connected device or simulator for this turn",
                insertText = "[@Phone](capability:phone)",
                icon = ComposerPopoverIcon.PHONE,
            ),
        )
        val categories = ComposerTriggerMenuLogic.bareAtCategories().rows.map { row ->
            val icon = when (row.insertText) {
                "@skill:" -> ComposerPopoverIcon.SKILL
                "@app:" -> ComposerPopoverIcon.COMPUTER
                "@file:" -> ComposerPopoverIcon.FOLDER
                "@thread:" -> ComposerPopoverIcon.THREAD
                else -> ComposerPopoverIcon.MENTION
            }
            ComposerPopoverRow(
                id = row.id,
                title = row.title,
                description = row.description.orEmpty(),
                insertText = row.insertText,
                icon = icon,
                trailingHint = row.insertText,
                keepsMenuOpen = true,
            )
        }
        val parsed = ComposerTriggerMenuLogic.parseMentionQuery(rawQuery)
        if (parsed.kind == null && parsed.text.isBlank()) {
            return ComposerPopoverState(
                trigger = activeQuery,
                sections = listOf(
                    ComposerPopoverSection("Capabilities", capabilities),
                    ComposerPopoverSection("Categories", categories),
                ),
                emptyMessage = null,
            )
        }
        val needle = parsed.text.trim().lowercase(Locale.ROOT)
        val sections = ArrayList<ComposerPopoverSection>()
        when (parsed.kind) {
            MentionKind.CAPABILITY -> {
                val rows = capabilities.filter { needle.isEmpty() || it.title.lowercase(Locale.ROOT).contains(needle) }
                if (rows.isNotEmpty()) sections += ComposerPopoverSection("Capabilities", rows)
            }
            MentionKind.SKILL -> {
                val rows = skills.filter {
                    needle.isEmpty() || it.name.lowercase(Locale.ROOT).contains(needle) || it.description.lowercase(Locale.ROOT).contains(needle)
                }.take(15).map { skill ->
                    ComposerPopoverRow(
                        id = "skill:${skill.name}",
                        title = "\$${skill.name}",
                        description = skill.description,
                        insertText = "\$${skill.name}",
                        icon = ComposerPopoverIcon.SKILL,
                    )
                }
                if (rows.isNotEmpty()) sections += ComposerPopoverSection("Skills", rows)
            }
            MentionKind.APP -> {
                val rows = apps.filter {
                    needle.isEmpty() || it.name.lowercase(Locale.ROOT).contains(needle) || it.bundleId.lowercase(Locale.ROOT).contains(needle)
                }.take(15).map { app ->
                    ComposerPopoverRow(
                        id = "app:${app.bundleId}",
                        title = app.name,
                        description = app.bundleId,
                        insertText = "@${app.name}",
                        icon = ComposerPopoverIcon.COMPUTER,
                    )
                }
                if (rows.isNotEmpty()) sections += ComposerPopoverSection("Apps", rows)
            }
            MentionKind.FILE -> {
                val rows = files.filter { needle.isEmpty() || it.lowercase(Locale.ROOT).contains(needle) }.take(15).map { path ->
                    val basename = path.substringAfterLast('/').substringAfterLast('\\')
                    ComposerPopoverRow(
                        id = "file:$path",
                        title = basename,
                        description = path,
                        insertText = ComposerTriggerMenuLogic.serializeFileLink(path),
                        icon = ComposerPopoverIcon.FOLDER,
                    )
                }
                if (rows.isNotEmpty()) sections += ComposerPopoverSection("Files", rows)
            }
            MentionKind.THREAD -> {
                val rows = threads.filter {
                    needle.isEmpty() || it.title.lowercase(Locale.ROOT).contains(needle) || it.threadId.lowercase(Locale.ROOT).contains(needle)
                }.take(15).map { t ->
                    val link = "[${t.title.replace("[", "&#91;").replace("]", "&#93;")}](goat-thread://v1/${t.threadId})"
                    ComposerPopoverRow(
                        id = "thread:${t.threadId}",
                        title = t.title,
                        description = t.machineName?.let { "Thread · $it" } ?: "Thread",
                        insertText = link,
                        icon = ComposerPopoverIcon.THREAD,
                    )
                }
                if (rows.isNotEmpty()) sections += ComposerPopoverSection("Threads", rows)
            }
            MentionKind.MODEL, null -> {
                val capRows = capabilities.filter { needle.isEmpty() || it.title.lowercase(Locale.ROOT).contains(needle) }
                if (capRows.isNotEmpty()) sections += ComposerPopoverSection("Capabilities", capRows)
                val fileRows = files.filter { it.lowercase(Locale.ROOT).contains(needle) }.take(5).map { path ->
                    val basename = path.substringAfterLast('/').substringAfterLast('\\')
                    ComposerPopoverRow(
                        id = "file:$path",
                        title = basename,
                        description = path,
                        insertText = ComposerTriggerMenuLogic.serializeFileLink(path),
                        icon = ComposerPopoverIcon.FOLDER,
                    )
                }
                if (fileRows.isNotEmpty()) sections += ComposerPopoverSection("Files", fileRows)
                val catRows = categories.filter { it.title.lowercase(Locale.ROOT).contains(needle) || it.description.lowercase(Locale.ROOT).contains(needle) }
                if (catRows.isNotEmpty()) sections += ComposerPopoverSection("Categories", catRows)
            }
        }
        return ComposerPopoverState(
            trigger = activeQuery,
            sections = sections,
            emptyMessage = if (sections.isEmpty()) ComposerTriggerMenuLogic.emptyMessage(ComposerTriggerKind.PATH, rawQuery, loading) else null,
        )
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
    val ownerKey = newTaskDictationOwnerKey(requestId)
    val binding = remember(ownerKey) { NewTaskVoiceDraftBinding(ownerKey) }
    binding.sync(draftText, caret, onDraftChange)
    VoiceInputBar(
        ownerKey = ownerKey,
        draft = binding,
        onSend = onSend,
        showIdleSend = false,
        transcriber = transcriber,
        label = "New thread",
        disabled = disabled,
        isFocused = true,
        unregisterDraftOnDispose = true,
        registry = LocalGlobalVoiceInputRegistry.current,
        embedded = true,
        modifier = modifier,
    )
}
