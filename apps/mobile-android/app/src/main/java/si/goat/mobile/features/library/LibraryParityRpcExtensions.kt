package si.goat.mobile.features.library

import java.security.MessageDigest
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.CheckpointRestoreResult
import si.goat.mobile.features.threads.CodexHooksRequestSpec
import si.goat.mobile.features.threads.ThreadControlExtendedOpsCodec
import si.goat.mobile.features.threads.ThreadLocationResult
import si.goat.mobile.features.threads.WorktreeRemoveTarget
import si.goat.mobile.features.git.GitBranchPrInfo
import si.goat.mobile.features.git.GitChangedFile
import si.goat.mobile.features.git.GitDeleteBranchOutcome
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.features.git.GitPreparePullRequestThreadOutcome
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.features.git.WorkspaceGitStatusEntry
import si.goat.mobile.features.git.WorkspaceGitStatusResult
import si.goat.mobile.features.git.WorkspaceSearchContentsResult
import si.goat.mobile.features.git.WorkspaceSearchMatch
import si.goat.mobile.features.git.WorkspaceSearchMatchRange
import si.goat.mobile.features.prs.data.PullRequestChangeType
import si.goat.mobile.features.prs.data.PullRequestDiffFileContentsResult
import si.goat.mobile.features.settings.AppEventAttemptRecord
import si.goat.mobile.features.settings.AppEventCatalogEntry
import si.goat.mobile.features.settings.AppearanceSettingsResult
import si.goat.mobile.features.settings.BotNotesWriteResult
import si.goat.mobile.features.settings.ComputerUseAppRecord
import si.goat.mobile.features.settings.ComputerUseAppsResult
import si.goat.mobile.features.settings.ComputerUseControlStateResult
import si.goat.mobile.features.settings.ComputerUsePermissionsResult
import si.goat.mobile.features.settings.DirectoryBrowseEntry
import si.goat.mobile.features.settings.DirectoryBrowseResult
import si.goat.mobile.features.settings.ForgeProviderStatusRecord
import si.goat.mobile.features.settings.GlobalSkillEntry
import si.goat.mobile.features.settings.GlobalSkillsInventoryResult
import si.goat.mobile.features.settings.PublishRepositoryResult
import si.goat.mobile.features.settings.VcsPatchResult
import si.goat.mobile.features.settings.WebhookDeliveryRecord

private const val MAX_COMPUTER_USE_REASON_CHARS = 512
private const val MAX_WORKSPACE_SEARCH_QUERY_CHARS = 256
private val VALID_PUBLISH_VISIBILITIES = setOf("private", "public")
private val VALID_PUBLISH_PROTOCOLS = setOf("auto", "ssh", "https")

internal fun JSONObject.optText(key: String): String = if (isNull(key)) "" else optString(key, "")
internal fun JSONObject.optNullableInt(key: String): Int? = if (has(key) && !isNull(key)) optInt(key) else null
internal fun JSONObject.optNullableLong(key: String): Long? = if (has(key) && !isNull(key)) optLong(key) else null
internal fun JSONObject.putTrimmed(key: String, value: String?) { value?.trim()?.takeIf { it.isNotEmpty() }?.let { put(key, it) } }

internal inline fun <T> JSONArray.mapObjects(transform: (JSONObject) -> T?): List<T> = buildList(length()) {
    for (i in 0 until length()) optJSONObject(i)?.let(transform)?.let(::add)
}

internal inline fun <T> JSONArray.mapObjectsIndexed(transform: (Int, JSONObject) -> T?): List<T> = buildList(length()) {
    for (i in 0 until length()) optJSONObject(i)?.let { transform(i, it) }?.let(::add)
}

private fun stableScopeHash(raw: String): String =
    MessageDigest.getInstance("SHA-256").digest(raw.toByteArray(Charsets.UTF_8)).take(8).joinToString("") { "%02x".format(it) }

internal suspend fun LiveLibraryAndMemoryClients.execListForgeProviders(
    environmentId: String, cwd: String?, threadId: String?,
): CoreValueResult<List<ForgeProviderStatusRecord>> {
    val cleanTid = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it).threadId.trim() }?.takeIf { it.isNotEmpty() }
    val isRemotePeer = runtime.resolveRouteTarget(environmentId)?.remoteMachine != null
    val params = JSONObject().apply {
        // remote_settings.rs:138 (skills_mcp_refusal): remote Source Control check without threadId must omit cwd.
        if (!(isRemotePeer && cleanTid == null)) putTrimmed("cwd", cwd)
        cleanTid?.let { put("threadId", it) }
    }
    val parse: (JSONObject) -> List<ForgeProviderStatusRecord> = { root ->
        (root.optJSONArray("forgeProviders") ?: JSONArray()).mapObjects { obj ->
            val kind = obj.optText("kind").trim().ifEmpty { obj.optText("provider").trim() }.ifEmpty { return@mapObjects null }
            val auth = obj.optJSONObject("auth")
            val authStatus = auth?.optText("status").orEmpty().lowercase()
            val status = obj.optText("status").lowercase()
            val configured = when {
                auth != null -> authStatus == "authenticated" || authStatus == "ready"
                obj.has("configured") -> obj.optBoolean("configured", false)
                else -> status == "ready" || status == "available"
            }
            ForgeProviderStatusRecord(
                provider = kind,
                configured = configured,
                account = auth?.optText("account").orEmpty().ifBlank { obj.optText("account") }.ifBlank { null },
                host = auth?.optText("host").orEmpty().ifBlank { obj.optText("host") }.ifBlank { null },
            )
        }
    }
    return performRoutedJsonRpc(environmentId, "forge_providers", params, parse = parse)
}

internal suspend fun LiveLibraryAndMemoryClients.execPublishRepository(
    environmentId: String, cwd: String, provider: String, repository: String,
    expectedAccount: String, visibility: String, remoteName: String, protocol: String, threadId: String?,
): CoreValueResult<PublishRepositoryResult> {
    val cCwd = cwd.trim(); val cProv = provider.trim(); val cRepo = repository.trim()
    val cAcct = expectedAccount.trim(); val cVis = visibility.trim().lowercase()
    val cRem = remoteName.trim(); val cProto = protocol.trim().lowercase()
    if (cCwd.isEmpty() || cProv.isEmpty() || cRepo.isEmpty() || cAcct.isEmpty() || cRem.isEmpty()) {
        return CoreValueResult.Failure("Missing required publish_repository parameters.")
    }
    if (cVis !in VALID_PUBLISH_VISIBILITIES || cProto !in VALID_PUBLISH_PROTOCOLS) {
        return CoreValueResult.Failure("Invalid visibility or protocol for publish_repository.")
    }
    val params = JSONObject().put("cwd", cCwd).put("provider", cProv).put("repository", cRepo)
        .put("expectedAccount", cAcct).put("visibility", cVis).put("remoteName", cRem).put("protocol", cProto)
        .apply { putTrimmed("threadId", threadId) }
    return performRoutedJsonRpc(environmentId, "publish_repository", params) { root ->
        val obj = root.optJSONObject("publishRepository") ?: root
        val url = obj.optJSONObject("repository")?.optText("url").orEmpty()
            .ifBlank { obj.optText("remoteUrl") }.ifBlank { obj.optText("url") }.ifBlank { null }
        PublishRepositoryResult(url, obj.optText("remoteName").ifBlank { cRem }, obj)
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execBrowseDirectory(
    environmentId: String, partialPath: String, cwd: String?,
): CoreValueResult<DirectoryBrowseResult> {
    val clean = partialPath.trim().ifEmpty { return CoreValueResult.Failure("partialPath must not be empty.") }
    val params = JSONObject().put("partialPath", clean).apply { putTrimmed("cwd", cwd) }
    return performRoutedJsonRpc(environmentId, "browse_directory", params) { root ->
        val obj = root.optJSONObject("directoryBrowse") ?: root
        val entries = (obj.optJSONArray("entries") ?: JSONArray()).mapObjects { e ->
            val full = e.optText("fullPath").trim().ifEmpty { e.optText("path").trim() }.ifEmpty { return@mapObjects null }
            DirectoryBrowseEntry(e.optText("name").ifBlank { full.substringAfterLast('/') }, full, e.optBoolean("isGitRepo", false))
        }
        DirectoryBrowseResult(obj.optText("parentPath").ifBlank { obj.optText("cwd") }.ifBlank { cwd.orEmpty() }, entries)
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execVcsPatch(
    environmentId: String, threadId: String, from: String, to: String, paths: List<String>, ignoreWhitespace: Boolean,
): CoreValueResult<VcsPatchResult> {
    val tid = threadId.trim(); val f = from.trim(); val t = to.trim()
    if (tid.isEmpty() || f.isEmpty() || t.isEmpty()) return CoreValueResult.Failure("threadId, from, and to are required for vcs_patch.")
    val params = JSONObject().put("threadId", tid).put("from", f).put("to", t)
        .put("paths", JSONArray(paths)).put("ignoreWhitespace", ignoreWhitespace)
    return performRoutedJsonRpc(environmentId, "vcs_patch", params, includeClientRequestId = false) { root ->
        val obj = root.optJSONObject("patch") ?: root
        VcsPatchResult(obj.optText("patch"), obj.optBoolean("truncated", false))
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execReadAppearance(environmentId: String): CoreValueResult<AppearanceSettingsResult> =
    performDirectOneHopRpc(environmentId, "read_appearance", JSONObject()) { root ->
        val obj = root.optJSONObject("appearance") ?: root
        AppearanceSettingsResult(
            theme = obj.optText("themeId").ifBlank { obj.optText("theme").ifBlank { null } },
            colorScheme = obj.optText("themeMode").ifBlank { obj.optText("colorScheme").ifBlank { null } },
            raw = obj,
        )
    }

internal suspend fun LiveLibraryAndMemoryClients.execStopComputerUse(
    environmentId: String, reason: String?,
): CoreValueResult<ComputerUseControlStateResult> {
    val sanitized = reason?.filter { !it.isISOControl() }?.trim()?.take(MAX_COMPUTER_USE_REASON_CHARS)?.takeIf { it.isNotEmpty() }
    val params = JSONObject().apply { sanitized?.let { put("reason", it) } }
    return performRoutedJsonRpc(environmentId, "stop_computer_use", params) { root ->
        val obj = root.optJSONObject("computerUseState") ?: root
        ComputerUseControlStateResult(obj.optBoolean("emergencyStopped", true), obj.optText("reason").ifBlank { sanitized }, obj.optNullableLong("stoppedAt"))
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execComputerUsePermissions(environmentId: String): CoreValueResult<ComputerUsePermissionsResult> =
    performRoutedJsonRpc(environmentId, "computer_use_permissions", JSONObject()) { root ->
        val obj = root.optJSONObject("computerUsePermissions") ?: root
        ComputerUsePermissionsResult(
            obj.optText("platform"), obj.optText("state"),
            obj.optText("accessibility").ifBlank { null }, obj.optText("screenRecording").ifBlank { null },
            obj.optText("nextStep").ifBlank { null }, obj.optNullableLong("checkedAt"),
        )
    }

internal fun LiveLibraryAndMemoryClients.execSubscribePullRequest(
    environmentId: String, cwd: String, host: String, repository: String, number: Int, threadId: String?,
): AutoCloseable? {
    val cCwd = cwd.trim(); val cRepo = repository.trim()
    if (cCwd.isEmpty() || cRepo.isEmpty() || number <= 0) return null
    val params = JSONObject().put("cwd", cCwd).put(
        "pullRequest",
        JSONObject().put("host", host.trim().ifEmpty { "github.com" }).put("repository", cRepo).put("number", number),
    ).apply { putTrimmed("threadId", threadId) }
    return openRoutedSubscription(environmentId, "pr:${environmentId.trim()}:$cRepo#$number", "subscribe_pull_request", params)
}

internal fun LiveLibraryAndMemoryClients.execSubscribeVcsBranch(environmentId: String, cwd: String, threadId: String?): AutoCloseable? {
    val cCwd = cwd.trim().ifEmpty { return null }
    return openRoutedSubscription(
        environmentId, "vcs-branch:${environmentId.trim()}:${stableScopeHash(cCwd)}", "subscribe_vcs_branch",
        JSONObject().put("cwd", cCwd).apply { putTrimmed("threadId", threadId) },
    )
}

internal fun LiveLibraryAndMemoryClients.execSubscribeWorkspace(
    environmentId: String, cwd: String, directories: List<String>, threadId: String?,
): AutoCloseable? {
    val cCwd = cwd.trim().ifEmpty { return null }
    return openRoutedSubscription(
        environmentId, "workspace:${environmentId.trim()}:${stableScopeHash(cCwd)}", "subscribe_workspace",
        JSONObject().put("cwd", cCwd).put("directories", JSONArray(directories)).apply { putTrimmed("threadId", threadId) },
    )
}

internal suspend fun LiveLibraryAndMemoryClients.execListWebhookDeliveries(
    environmentId: String, scheduledTaskId: String, deliveryId: String?,
): CoreValueResult<List<WebhookDeliveryRecord>> {
    val taskId = scheduledTaskId.trim().ifEmpty { return CoreValueResult.Failure("scheduledTaskId is required.") }
    val params = JSONObject().put("scheduledTaskId", taskId).apply { putTrimmed("deliveryId", deliveryId) }
    return performLocalUiGuardedRpc(environmentId, "list_webhook_deliveries", params) { root ->
        (root.optJSONArray("webhookDeliveries") ?: JSONArray()).mapObjects { obj ->
            val id = obj.optText("id").trim().ifEmpty { obj.optText("deliveryId").trim() }.ifEmpty { return@mapObjects null }
            WebhookDeliveryRecord(
                deliveryId = id,
                status = obj.optText("outcome").ifBlank { obj.optText("status") }.ifBlank { "unknown" },
                receivedAt = obj.optText("receivedAt").ifBlank { null },
                error = obj.optText("error").ifBlank { null },
                payloadPreview = obj.optText("body").ifBlank { obj.optText("payloadPreview") }.ifBlank { null },
            )
        }
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execReplayWebhookDelivery(
    environmentId: String, scheduledTaskId: String, deliveryId: String,
): CoreValueResult<String> {
    val t = scheduledTaskId.trim(); val d = deliveryId.trim()
    if (t.isEmpty() || d.isEmpty()) return CoreValueResult.Failure("scheduledTaskId and deliveryId are required.")
    return performLocalUiGuardedRpc(environmentId, "replay_webhook_delivery", JSONObject().put("scheduledTaskId", t).put("deliveryId", d)) { root ->
        root.optText("webhookDeliveryId").ifBlank { d }
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execTestWebhookTask(
    environmentId: String, scheduledTaskId: String, body: String?,
): CoreValueResult<String> {
    val t = scheduledTaskId.trim().ifEmpty { return CoreValueResult.Failure("scheduledTaskId is required.") }
    val params = JSONObject().put("scheduledTaskId", t).apply { body?.let { put("body", it) } }
    return performLocalUiGuardedRpc(environmentId, "test_webhook_task", params) { root ->
        root.optText("webhookDeliveryId").ifBlank { root.optJSONObject("scheduledTaskRun")?.optText("runId").orEmpty() }.ifBlank { t }
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execListAppEventCatalog(environmentId: String): CoreValueResult<List<AppEventCatalogEntry>> =
    performLocalUiGuardedRpc(environmentId, "list_app_event_catalog", JSONObject()) { root ->
        (root.optJSONArray("appEventCatalog") ?: JSONArray()).mapObjects { obj ->
            val id = obj.optText("connectionId").trim().ifEmpty { obj.optText("id").trim() }.ifEmpty { return@mapObjects null }
            AppEventCatalogEntry(id, obj.optText("label").ifBlank { id },
                obj.optText("unavailableReason").ifBlank { obj.optText("description") }.ifBlank { null })
        }
    }

private fun parseAppEventAttempt(obj: JSONObject, fallbackId: String? = null): AppEventAttemptRecord? {
    val id = obj.optText("id").trim().ifEmpty { obj.optText("attemptId").trim() }.ifEmpty { fallbackId.orEmpty() }
    if (id.isEmpty()) return null
    val outcome = obj.optText("outcome").ifBlank { obj.optText("status") }.ifBlank { null }
    val matched = outcome?.let { it.equals("started", true) || it.equals("joined", true) } ?: obj.optBoolean("matched", false)
    val createdAt = obj.optText("receivedAt").ifBlank { obj.optText("createdAt") }.ifBlank { null }
    return AppEventAttemptRecord(id, matched, outcome, createdAt)
}

internal suspend fun LiveLibraryAndMemoryClients.execListAppEventAttempts(
    environmentId: String, scheduledTaskId: String,
): CoreValueResult<List<AppEventAttemptRecord>> {
    val t = scheduledTaskId.trim().ifEmpty { return CoreValueResult.Failure("scheduledTaskId is required.") }
    return performLocalUiGuardedRpc(environmentId, "list_app_event_attempts", JSONObject().put("scheduledTaskId", t)) { root ->
        (root.optJSONArray("appEventAttempts") ?: JSONArray()).mapObjects { parseAppEventAttempt(it) }
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execTestAppEventTask(
    environmentId: String, scheduledTaskId: String, text: String?,
): CoreValueResult<AppEventAttemptRecord> {
    val t = scheduledTaskId.trim().ifEmpty { return CoreValueResult.Failure("scheduledTaskId is required.") }
    val params = JSONObject().put("scheduledTaskId", t).apply { text?.let { put("text", it) } }
    return performLocalUiGuardedRpc(environmentId, "test_app_event_task", params) { root ->
        parseAppEventAttempt(root.optJSONObject("appEventAttempt") ?: root, fallbackId = t)!!
    }
}

private fun parseComputerUseApps(root: JSONObject, fallbackThreadId: String): ComputerUseAppsResult {
    val c = root.optJSONObject("computerUseApps") ?: root
    val apps = (c.optJSONArray("apps") ?: JSONArray()).mapObjects { obj ->
        val app = obj.optText("app").trim().ifEmpty { return@mapObjects null }
        ComputerUseAppRecord(app, obj.optText("bundleId").ifBlank { null })
    }
    return ComputerUseAppsResult(c.optText("threadId").ifBlank { fallbackThreadId }, apps)
}

internal suspend fun LiveLibraryAndMemoryClients.execListComputerUseApps(
    environmentId: String, threadId: String,
): CoreValueResult<ComputerUseAppsResult> {
    val tid = HostScopedThreadId.parse(threadId.trim()).threadId.trim().ifEmpty { return CoreValueResult.Failure("threadId is required.") }
    return performRoutedJsonRpc(environmentId, "list_computer_use_apps", JSONObject().put("threadId", tid)) { parseComputerUseApps(it, tid) }
}

internal suspend fun LiveLibraryAndMemoryClients.execResumeComputerUse(environmentId: String): CoreValueResult<ComputerUseControlStateResult> =
    performRoutedJsonRpc(environmentId, "resume_computer_use", JSONObject()) { root ->
        val obj = root.optJSONObject("computerUseState") ?: root
        ComputerUseControlStateResult(obj.optBoolean("emergencyStopped", false), obj.optText("reason").ifBlank { null }, obj.optNullableLong("stoppedAt"))
    }

internal suspend fun LiveLibraryAndMemoryClients.execRevokeComputerUseApp(
    environmentId: String, threadId: String, app: String,
): CoreValueResult<ComputerUseAppsResult> {
    val tid = HostScopedThreadId.parse(threadId.trim()).threadId.trim(); val cleanApp = app.trim()
    if (tid.isEmpty() || cleanApp.isEmpty()) return CoreValueResult.Failure("threadId and app are required.")
    return performRoutedJsonRpc(environmentId, "revoke_computer_use_app", JSONObject().put("threadId", tid).put("app", cleanApp)) {
        parseComputerUseApps(it, tid)
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execRescanGlobalSkills(
    environmentId: String, threadId: String?, cwd: String?, includeBuiltIn: Boolean?,
): CoreValueResult<GlobalSkillsInventoryResult> {
    val cleanTid = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it).threadId.trim() }?.takeIf { it.isNotEmpty() }
    val isRemotePeer = runtime.resolveRouteTarget(environmentId)?.remoteMachine != null
    val params = JSONObject().apply {
        cleanTid?.let { put("threadId", it) }
        if (!isRemotePeer) putTrimmed("cwd", cwd)
        includeBuiltIn?.let { put("includeBuiltIn", it) }
    }
    val parse: (JSONObject) -> GlobalSkillsInventoryResult = { root ->
        val arr = (root.optJSONObject("globalSkills") ?: root).optJSONArray("skills") ?: JSONArray()
        GlobalSkillsInventoryResult(
            arr.mapObjects { obj ->
                val name = obj.optText("name").trim().ifEmpty { return@mapObjects null }
                val builtIn = obj.optText("scope").trim().equals("builtin", true) || obj.optBoolean("builtIn", false)
                GlobalSkillEntry(name, obj.optText("description").ifBlank { null }, obj.optText("path").ifBlank { null }, builtIn)
            },
        )
    }
    return performRoutedJsonRpc(environmentId, "rescan_global_skills", params, parse = parse)
}

internal suspend fun LiveLibraryAndMemoryClients.execWriteBotNotes(
    environmentId: String, botId: String, text: String, expectedRevision: String?,
): CoreValueResult<BotNotesWriteResult> {
    val cleanBot = botId.trim().ifEmpty { return CoreValueResult.Failure("botId is required.") }
    val params = JSONObject().put("botId", cleanBot).put("text", text).apply { putTrimmed("expectedRevision", expectedRevision) }
    return performDirectOneHopRpc(environmentId, "write_bot_notes", params) { root ->
        val obj = root.optJSONObject("notes") ?: root
        BotNotesWriteResult(obj.optText("revision").ifBlank { null }, obj.optJSONArray("notes")?.length() ?: 0, obj.optBoolean("truncated", false))
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execGitDeleteBranch(
    environmentId: String, cwd: String, branch: String, force: Boolean, threadId: String?,
): CoreValueResult<GitDeleteBranchOutcome> {
    val cCwd = cwd.trim(); val cBranch = branch.trim()
    if (cCwd.isEmpty() || cBranch.isEmpty()) return CoreValueResult.Failure("cwd and branch are required for git_delete_branch.")
    val cleanTid = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it).threadId.trim() }
    val params = JSONObject().put("cwd", cCwd).put("branch", cBranch).put("force", force).apply { putTrimmed("threadId", cleanTid) }
    return performRoutedJsonRpc(environmentId, "git_delete_branch", params) { root ->
        val obj = root.optJSONObject("gitDeleteBranch") ?: root
        GitDeleteBranchOutcome(obj.optText("branch").ifBlank { cBranch }, obj.optBoolean("deleted", true))
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execGitPreparePullRequestThread(
    environmentId: String, cwd: String, reference: String, mode: GitPreparePullRequestThreadMode, threadId: String?,
): CoreValueResult<GitPreparePullRequestThreadOutcome> {
    val cCwd = cwd.trim(); val cRef = reference.trim()
    if (cCwd.isEmpty() || cRef.isEmpty()) return CoreValueResult.Failure("cwd and reference are required for git_prepare_pull_request_thread.")
    val params = JSONObject().put("cwd", cCwd).put("reference", cRef).put("mode", mode.wireValue).apply { putTrimmed("threadId", threadId) }
    return performRoutedJsonRpc(environmentId, "git_prepare_pull_request_thread", params) { root ->
        val obj = root.optJSONObject("gitPreparePullRequestThread") ?: root
        val parsedMode = if (obj.optText("mode").equals("local", true)) GitPreparePullRequestThreadMode.LOCAL else mode
        GitPreparePullRequestThreadOutcome(
            obj.optText("branch").ifBlank { "pr/$cRef" }, obj.optText("worktreePath").ifBlank { null },
            parsedMode, obj.optText("cwd").ifBlank { cCwd },
        )
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execPullRequestDiffFileContents(
    environmentId: String, cwd: String, host: String, repository: String, number: Int,
    changeType: PullRequestChangeType, oldPath: String, newPath: String, commit: String?, threadId: String?,
): CoreValueResult<PullRequestDiffFileContentsResult> {
    val cCwd = cwd.trim(); val cRepo = repository.trim()
    if (cCwd.isEmpty() || cRepo.isEmpty() || number <= 0 || oldPath.isBlank() || newPath.isBlank()) {
        return CoreValueResult.Failure("Valid cwd, repository, PR number, oldPath, and newPath are required.")
    }
    val params = JSONObject().put("cwd", cCwd)
        .put("pullRequest", JSONObject().put("host", host.trim().ifEmpty { "github.com" }).put("repository", cRepo).put("number", number))
        .put("changeType", changeType.wireValue).put("oldPath", oldPath).put("newPath", newPath)
        .apply { putTrimmed("commit", commit); putTrimmed("threadId", threadId) }
    return performRoutedJsonRpc(environmentId, "pull_request_diff_file_contents", params) { root ->
        val obj = root.optJSONObject("pullRequestDiffFileContents") ?: root
        fun optStr(a: String, b: String): String? = when {
            obj.has(a) && !obj.isNull(a) -> obj.optString(a)
            obj.has(b) && !obj.isNull(b) -> obj.optString(b)
            else -> null
        }
        PullRequestDiffFileContentsResult(optStr("oldContents", "oldContent"), optStr("newContents", "newContent"),
            obj.optBoolean("truncated", false), obj.optBoolean("binary", false))
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execVcsRefreshUpstream(
    environmentId: String, cwd: String, threadId: String?, includePr: Boolean, includeBranchChanges: Boolean,
): CoreValueResult<GitThreadStatusSnapshot> {
    val cCwd = cwd.trim().ifEmpty { return CoreValueResult.Failure("cwd is required for vcs_refresh_upstream.") }
    val params = JSONObject().put("cwd", cCwd).put("includePr", includePr).put("includeBranchChanges", includeBranchChanges)
        .apply { putTrimmed("threadId", threadId) }
    return performRoutedJsonRpc(environmentId, "vcs_refresh_upstream", params) { root ->
        val obj = root.optJSONObject("gitStatus") ?: root.optJSONObject("status") ?: root
        val files = (obj.optJSONObject("workingTree")?.optJSONArray("files") ?: obj.optJSONArray("files") ?: JSONArray()).mapObjects { f ->
            val p = f.optText("path").ifBlank { return@mapObjects null }
            GitChangedFile(p, f.optInt("insertions", 0), f.optInt("deletions", 0))
        }
        val pr = obj.optJSONObject("pr")?.let { p ->
            p.optInt("number", 0).takeIf { it > 0 }?.let { GitBranchPrInfo(it, p.optText("state").ifBlank { "open" }, p.optText("url").ifBlank { null }) }
        }
        val branch = obj.optText("refName").ifBlank { obj.optText("branch").ifBlank { null } }
        val scp = obj.optJSONObject("sourceControlProvider")
        GitThreadStatusSnapshot(
            isRepo = obj.optBoolean("isRepo", true),
            refName = branch,
            threadBranch = obj.optText("threadBranch").ifBlank { branch },
            isDefaultRef = obj.optBoolean("isDefaultRef", false),
            hasPrimaryRemote = obj.optBoolean("hasPrimaryRemote", false),
            hasUpstream = obj.optBoolean("hasUpstream", false),
            aheadCount = obj.optInt("aheadCount", 0),
            behindCount = obj.optInt("behindCount", 0),
            aheadOfDefaultCount = obj.optNullableInt("aheadOfDefaultCount"),
            hasWorkingTreeChanges = obj.optBoolean("hasWorkingTreeChanges", files.isNotEmpty()),
            workingTreeFiles = files,
            pr = pr,
            cwd = obj.optText("cwd").ifBlank { cCwd },
            worktreePath = obj.optText("worktreePath").ifBlank { null },
            repositoryHost = obj.optText("repositoryHost").ifBlank { scp?.optText("host").orEmpty().ifBlank { null } },
            repositoryName = obj.optText("repositoryName").ifBlank { scp?.optText("repository").orEmpty().ifBlank { null } },
        )
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execWorkspaceGitStatus(
    environmentId: String, cwd: String, threadId: String?,
): CoreValueResult<WorkspaceGitStatusResult> {
    val cCwd = cwd.trim().ifEmpty { return CoreValueResult.Failure("cwd is required for workspace_git_status.") }
    val params = JSONObject().put("cwd", cCwd).apply { putTrimmed("threadId", threadId) }
    return performRoutedJsonRpc(environmentId, "workspace_git_status", params) { root ->
        val obj = root.optJSONObject("workspaceGitStatus") ?: root
        val entries = (obj.optJSONArray("entries") ?: JSONArray()).mapObjects { e ->
            val p = e.optText("path").trim().ifEmpty { return@mapObjects null }
            WorkspaceGitStatusEntry(p, e.optText("status").ifBlank { "modified" })
        }
        WorkspaceGitStatusResult(entries, obj.optBoolean("truncated", false))
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execWorkspaceSearchContents(
    environmentId: String, cwd: String, query: String, limit: Int,
    caseSensitive: Boolean, wholeWord: Boolean, useRegex: Boolean, threadId: String?,
): CoreValueResult<WorkspaceSearchContentsResult> {
    val cCwd = cwd.trim()
    if (cCwd.isEmpty() || query.isEmpty() || query.length > MAX_WORKSPACE_SEARCH_QUERY_CHARS) {
        return CoreValueResult.Failure("Valid cwd and non-empty query (<= 256 chars) are required for workspace_search_contents.")
    }
    val input = JSONObject().put("cwd", cCwd).put("query", query).put("limit", limit.coerceIn(1, 500))
        .put("caseSensitive", caseSensitive).put("wholeWord", wholeWord).put("useRegex", useRegex)
    val params = JSONObject().put("input", input).apply { putTrimmed("threadId", threadId) }
    return performRoutedJsonRpc(environmentId, "workspace_search_contents", params) { root ->
        val obj = root.optJSONObject("workspaceSearchContents") ?: root
        val matches = (obj.optJSONArray("matches") ?: JSONArray()).mapObjects { m ->
            val p = m.optText("path").trim().ifEmpty { return@mapObjects null }
            val ranges = (m.optJSONArray("matchRanges") ?: JSONArray()).mapObjects { r ->
                WorkspaceSearchMatchRange(r.optInt("start", 0), r.optInt("end", 0))
            }
            WorkspaceSearchMatch(p, m.optInt("lineNumber", 1), m.optText("lineContent"), ranges)
        }
        WorkspaceSearchContentsResult(matches, obj.optBoolean("truncated", false), obj.optText("regexFallbackError").ifBlank { null })
    }
}

// ---- P1-A5 & P1-A7: Checkpoint Restore/Redo, Codex Hooks, Project Clone Cancel, Remove Worktree, Machine/Locate & Storage Cleanup ----

internal suspend fun LiveLibraryAndMemoryClients.execCheckpointRestore(
    environmentId: String,
    threadId: String,
    checkpointId: String,
    dryRun: Boolean,
    expectedPlanHash: String?,
): CoreValueResult<CheckpointRestoreResult> {
    val scoped = HostScopedThreadId.parse(threadId.trim())
    val effectiveEnv = scoped.environmentId.trim().ifEmpty { environmentId.trim() }
    val isRemote = runtime.resolveRouteTarget(effectiveEnv)?.remoteMachine != null ||
        (environmentId.isNotBlank() && runtime.resolveRouteTarget(environmentId)?.remoteMachine != null)
    if (isRemote) {
        return CoreValueResult.Failure("checkpoint_restore is only supported on a direct local host.", isUnavailable = true, errorCode = "local_ui_only")
    }
    val params = ThreadControlExtendedOpsCodec.checkpointRestoreParams(scoped.threadId, checkpointId, dryRun, expectedPlanHash)
        ?: return CoreValueResult.Failure("Invalid checkpoint_restore parameters.", errorCode = "invalid_request")
    return performDirectOneHopRpc(effectiveEnv, "checkpoint_restore", params, includeClientRequestId = false) {
        ThreadControlExtendedOpsCodec.parseCheckpointRestoreResult(it)
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execCheckpointRedo(
    environmentId: String,
    threadId: String,
    redoId: String,
): CoreValueResult<CheckpointRestoreResult> {
    val scoped = HostScopedThreadId.parse(threadId.trim())
    val effectiveEnv = scoped.environmentId.trim().ifEmpty { environmentId.trim() }
    val isRemote = runtime.resolveRouteTarget(effectiveEnv)?.remoteMachine != null ||
        (environmentId.isNotBlank() && runtime.resolveRouteTarget(environmentId)?.remoteMachine != null)
    if (isRemote) {
        return CoreValueResult.Failure("checkpoint_redo is only supported on a direct local host.", isUnavailable = true, errorCode = "local_ui_only")
    }
    val params = ThreadControlExtendedOpsCodec.checkpointRedoParams(scoped.threadId, redoId)
        ?: return CoreValueResult.Failure("Invalid checkpoint_redo parameters.", errorCode = "invalid_request")
    return performDirectOneHopRpc(effectiveEnv, "checkpoint_redo", params, includeClientRequestId = false) {
        ThreadControlExtendedOpsCodec.parseCheckpointRestoreResult(it)
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execCodexHooks(
    environmentId: String,
    request: CodexHooksRequestSpec,
): CoreValueResult<JSONObject> {
    val scopedThreadEnv = request.threadId?.trim()?.takeIf { it.isNotEmpty() }
        ?.let { HostScopedThreadId.parse(it).environmentId.trim().takeIf(String::isNotEmpty) }
    val effectiveEnv = scopedThreadEnv ?: environmentId
    val isRemote = runtime.resolveRouteTarget(effectiveEnv)?.remoteMachine != null
    val params = ThreadControlExtendedOpsCodec.codexHooksParams(request, isRemotePeer = isRemote)
        ?: return CoreValueResult.Failure("Invalid codex_hooks parameters.", errorCode = "invalid_request")
    return performRoutedJsonRpc(effectiveEnv, "codex_hooks", params) { it }
}

internal suspend fun LiveLibraryAndMemoryClients.execCancelProjectClone(
    environmentId: String,
    cloneId: String,
): CoreValueResult<JSONObject> {
    val isRemote = runtime.resolveRouteTarget(environmentId)?.remoteMachine != null
    if (isRemote) {
        return CoreValueResult.Failure("cancel_project_clone is only supported on a direct local host.", isUnavailable = true, errorCode = "local_ui_only")
    }
    val params = ThreadControlExtendedOpsCodec.cancelProjectCloneParams(cloneId)
        ?: return CoreValueResult.Failure("Invalid cancel_project_clone parameters.", errorCode = "invalid_request")
    return performDirectOneHopRpc(environmentId, "cancel_project_clone", params) { it }
}

internal suspend fun LiveLibraryAndMemoryClients.execRemoveWorktree(
    environmentId: String,
    target: WorktreeRemoveTarget,
    force: Boolean?,
    deleteBranch: Boolean?,
    deleteUnsavedBranch: Boolean?,
): CoreValueResult<JSONObject> {
    val effectiveEnv = when (target) {
        is WorktreeRemoveTarget.Thread -> HostScopedThreadId.parse(target.threadId.trim()).environmentId.trim().ifEmpty { environmentId }
        is WorktreeRemoveTarget.Path -> environmentId
    }
    val isRemote = runtime.resolveRouteTarget(effectiveEnv)?.remoteMachine != null
    if (target is WorktreeRemoveTarget.Path && isRemote) {
        return CoreValueResult.Failure("remove_worktree by path is only valid on a direct local host.", isUnavailable = true, errorCode = "invalid_request")
    }
    val params = ThreadControlExtendedOpsCodec.removeWorktreeParams(target, force, deleteBranch, deleteUnsavedBranch)
        ?: return CoreValueResult.Failure("Invalid remove_worktree parameters.", errorCode = "invalid_request")
    return when (target) {
        is WorktreeRemoveTarget.Path -> performDirectOneHopRpc(effectiveEnv, "remove_worktree", params) { it }
        is WorktreeRemoveTarget.Thread -> performRoutedJsonRpc(effectiveEnv, "remove_worktree", params) { it }
    }
}

internal suspend fun LiveLibraryAndMemoryClients.execOpenMachine(
    environmentId: String,
    machineNodeId: String,
    machineName: String,
): CoreValueResult<JSONObject> {
    val params = ThreadControlExtendedOpsCodec.openMachineParams(machineNodeId, machineName)
        ?: return CoreValueResult.Failure("Invalid open_machine parameters.", errorCode = "invalid_request")
    val transportEnv = runtime.resolveRouteTarget(machineNodeId)?.transportEnvironmentId
        ?.takeUnless { it == machineNodeId && runtime.resolveAttachedSocket(machineNodeId) == null }
        ?: runtime.resolveRouteTarget(environmentId)?.transportEnvironmentId
        ?: environmentId
    return performDirectOneHopRpc(transportEnv, "open_machine", params) { it }
}

internal suspend fun LiveLibraryAndMemoryClients.execLocateThread(
    environmentId: String,
    threadId: String,
): CoreValueResult<ThreadLocationResult> {
    val cleanTid = HostScopedThreadId.parse(threadId.trim()).threadId.trim()
    val params = ThreadControlExtendedOpsCodec.locateThreadParams(cleanTid)
        ?: return CoreValueResult.Failure("Invalid locate_thread parameters.", errorCode = "invalid_request")
    val transportEnv = runtime.resolveRouteTarget(environmentId)?.transportEnvironmentId ?: environmentId
    return performDirectOneHopRpc(transportEnv, "locate_thread", params) {
        ThreadControlExtendedOpsCodec.parseThreadLocationResult(it, cleanTid)
    }
}

internal fun LiveLibraryAndMemoryClients.execSubscribeStorageCleanup(environmentId: String): AutoCloseable? =
    openRoutedSubscription(environmentId, "storage-cleanup:${environmentId.trim()}", "subscribe_storage_cleanup", null)

internal suspend fun LiveLibraryAndMemoryClients.execRunStorageCleanup(
    environmentId: String,
    background: Boolean,
): CoreValueResult<JSONObject> {
    val isRemote = runtime.resolveRouteTarget(environmentId)?.remoteMachine != null
    val params = ThreadControlExtendedOpsCodec.runStorageCleanupParams(background, isRemotePeer = isRemote)
    return performRoutedJsonRpc(environmentId, "run_storage_cleanup", params) { it }
}
