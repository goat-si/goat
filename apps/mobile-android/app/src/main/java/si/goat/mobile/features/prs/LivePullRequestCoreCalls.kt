package si.goat.mobile.features.prs

import si.goat.mobile.features.prs.data.ForgeLinks
import java.net.URLDecoder
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.applyCapabilitiesPayload
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.inferProviderFromHost
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseActivity
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseActor
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseActors
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseChecks
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseChecksState
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseDetail
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseEntry
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseLabels
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseMergeability
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseReviewDecision
import si.goat.mobile.features.prs.LivePullRequestJsonParsers.parseState
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestChangeBreakdown
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.data.PullRequestDiffRevision
import si.goat.mobile.features.prs.data.PullRequestDiffStat
import si.goat.mobile.features.prs.data.PullRequestEditableCommentKind
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestFileViewed
import si.goat.mobile.features.prs.data.PullRequestFileViewedChange
import si.goat.mobile.features.prs.data.PullRequestFileViewedState
import si.goat.mobile.features.prs.data.PullRequestFilesViewedResult
import si.goat.mobile.features.prs.data.PullRequestFilterOptions
import si.goat.mobile.features.prs.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.prs.data.PullRequestForgeAction
import si.goat.mobile.features.prs.data.PullRequestHostState
import si.goat.mobile.features.prs.data.PullRequestIdentity
import si.goat.mobile.features.prs.data.PullRequestLabel
import si.goat.mobile.features.prs.data.PullRequestLabelCandidate
import si.goat.mobile.features.prs.data.PullRequestLabelCandidateList
import si.goat.mobile.features.prs.data.PullRequestLinkedThread
import si.goat.mobile.features.prs.data.PullRequestListEntry
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListProjectError
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestPairingScopes
import si.goat.mobile.features.prs.data.PullRequestProviderSummary
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewGuideResult
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidateList
import si.goat.mobile.features.prs.data.PullRequestReviewerKind
import si.goat.mobile.features.prs.data.PullRequestStack
import si.goat.mobile.features.prs.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.prs.data.PullRequestThreadCommentsResult
import si.goat.mobile.features.prs.data.PullRequestUpdateInput
import si.goat.mobile.features.prs.data.RustWave2PrStoreAdapter
import si.goat.mobile.features.prs.data.ThreadPullRequestLink
import si.goat.mobile.features.prs.data.ThreadPullRequestLinkSource
import si.goat.mobile.features.prs.data.ThreadPullRequestSnapshot
import si.goat.mobile.features.prs.data.ThreadPullRequestWatchStates
import si.goat.mobile.features.prs.data.cardPullRequestWatches
import si.goat.mobile.features.prs.data.toWire
import si.goat.mobile.features.prs.list.PullRequestEnvironmentFallbackResolver

/**
 * Live 34-method [PullRequestCoreCalls] implementation over canonical GOAT 2 `pull_request_*` and
 * `*_thread_pull_request` host RPCs, hydrating [RustWave2PrStoreAdapter] (`PrStoreHandle`).
 */
internal class LivePullRequestCoreCalls(
    private val runtime: LiveGoatCoreClientRuntime,
    internal val prStore: RustWave2PrStoreAdapter = RustWave2PrStoreAdapter.create(),
) : PullRequestCoreCalls {

    private data class ProjectTarget(val id: String, val title: String, val workspaceRoot: String)

    internal data class PullRequestCheckLogResult(val log: String?, val detail: String?)
    internal data class PullRequestAssigneeCandidate(val id: String, val login: String, val name: String?, val avatarUrl: String?, val isAssigned: Boolean)
    internal data class PullRequestAssigneeCandidateList(val candidates: List<PullRequestAssigneeCandidate>, val truncated: Boolean)
    internal data class PullRequestMilestoneCandidate(val number: Int, val title: String, val description: String?, val dueOn: String?, val isCurrent: Boolean)
    internal data class PullRequestMilestoneCandidateList(val candidates: List<PullRequestMilestoneCandidate>, val truncated: Boolean)

    private val observedSeq = AtomicLong(1L)
    private val watchStates = ThreadPullRequestWatchStates(runtime.clockMs)
    private val hostState = PullRequestHostState(runtime)

    private fun pullRequestEnvironments(): List<PullRequestEnvironment> = runtime.workspaceFlow.value.hosts.map { host ->
        PullRequestEnvironment(
            id = host.id,
            name = host.name,
            connected = host.isOnline || runtime.isConnected(host.id),
            canWriteSourceControl = hostState.grants(host.id, PullRequestPairingScopes.SOURCE_CONTROL_WRITE),
            canOperate = hostState.grants(host.id, PullRequestPairingScopes.ORCHESTRATION_OPERATE),
            canWatch = true,
            linksThreads = true,
            reviewGuidesEnabled = false,
            canManageThreadLinks = false,
            pairedEnvironmentId = hostState.transportOf(host.id),
        )
    }

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun isAbsolutePath(path: String?): Boolean {
        val p = path?.trim().orEmpty()
        return p.isNotEmpty() && p != "." &&
            (p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/')))
    }

    private fun isValidAuthorHandle(raw: String): Boolean =
        raw.isNotEmpty() && raw.length <= 39 && !raw.startsWith('-') && !raw.endsWith('-') &&
            "--" !in raw && raw.all { it.isLetterOrDigit() || it == '-' }

    private fun isValidRepositorySlug(raw: String): Boolean =
        raw.split('/').let { parts -> parts.size >= 2 && parts.all { it.isNotBlank() && !it.any(Char::isWhitespace) } }

    private fun refJson(ref: PullRequestRef): JSONObject {
        require(ref.number > 0) { "Pull request number must be positive." }
        require(isValidRepositorySlug(ref.repository)) { "Pull request repository is invalid." }
        return JSONObject()
            .put("host", ForgeLinks.hostOf(ref, runtime.newTaskCatalogFlow.value.projects))
            .put("repository", ref.repository.trim())
            .put("number", ref.number)
    }

    private fun registeredProjects(environmentId: String): List<ProjectTarget> {
        val direct = runtime.frames.projectsForEnvironment(environmentId).mapNotNull { proj ->
            val root = proj.workspaceRoot.trim().takeIf(::isAbsolutePath) ?: return@mapNotNull null
            ProjectTarget(proj.id, proj.title.ifBlank { root.substringAfterLast('/') }, root)
        }
        if (direct.isNotEmpty()) return direct
        val seen = LinkedHashMap<String, ProjectTarget>()
        for (thread in runtime.workspaceFlow.value.threads) {
            if (thread.environmentId != environmentId) continue
            val root = (thread.workspaceRoot ?: thread.threadCwd)?.trim()?.takeIf(::isAbsolutePath) ?: continue
            seen.putIfAbsent(root, ProjectTarget(root, thread.projectName.ifBlank { root.substringAfterLast('/') }, root))
        }
        return seen.values.toList()
    }

    private fun projectCwdOrNull(environmentId: String, projectId: String): String? {
        val projects = registeredProjects(environmentId)
        return projects.firstOrNull { it.id == projectId }?.workspaceRoot
            ?: projectId.trim().takeIf(::isAbsolutePath)
            ?: projects.firstOrNull()?.workspaceRoot
    }

    private fun decodeThreadId(environmentId: String, threadId: String): Pair<String, String> {
        val parsed = HostScopedThreadId.parse(threadId, environmentId)
        val raw = parsed.threadId
        if (raw.startsWith(REMOTE_THREAD_PREFIX)) {
            val rest = raw.removePrefix(REMOTE_THREAD_PREFIX)
            val sep = rest.indexOf(':')
            if (sep in 1 until rest.lastIndex) {
                val nodeId = runCatching { URLDecoder.decode(rest.substring(0, sep), "UTF-8") }
                    .getOrDefault(rest.substring(0, sep)).trim()
                val innerTid = rest.substring(sep + 1)
                if (nodeId.isNotEmpty() && innerTid.isNotEmpty()) return nodeId to innerTid
            }
        }
        return parsed.environmentId.ifBlank { environmentId } to raw
    }

    private suspend inline fun <T> rpc(
        environmentId: String,
        method: String,
        params: JSONObject,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val targetEnv = transportEnv ?: environmentId
        if (machineRef != null && !params.has("machine")) params.put("machine", machineRef)
        return when (val res = runtime.performCanonicalRpc(targetEnv, method, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()))
        }
    }

    private suspend fun unitRpc(environmentId: String, method: String, params: JSONObject): CoreValueResult<Unit> =
        rpc(environmentId, method, params) { Unit }

    /** [ref], or the same pull request through another computer when its own cannot answer and both may share it. */
    private fun resolveEffectivePrRef(ref: PullRequestRef, isWrite: Boolean): PullRequestRef {
        val online = runtime.isConnected(ref.environmentId)
        val hasCwd = projectCwdOrNull(ref.environmentId, ref.projectId) != null
        if (online && hasCwd) return ref
        val prEnvs = pullRequestEnvironments().map { if (it.id == ref.environmentId && !hasCwd) it.copy(connected = false) else it }
        return PullRequestEnvironmentFallbackResolver.resolveFallbackRef(
            ref = ref,
            catalog = runtime.newTaskCatalogFlow.value,
            mayAnswer = { runtime.pullRequestRouting.allows(ref.environmentId, it, isWrite) },
            prEnvironments = prEnvs,
            treatRequestedAsFailed = !online || !hasCwd,
        )?.takeIf { projectCwdOrNull(it.environmentId, it.projectId) != null } ?: ref
    }

    private suspend inline fun <T> prRpc(
        ref: PullRequestRef,
        method: String,
        extra: JSONObject.() -> Unit = {},
        isWrite: Boolean = false,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val effectiveRef = resolveEffectivePrRef(ref, isWrite)
        val cwd = projectCwdOrNull(effectiveRef.environmentId, effectiveRef.projectId)
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val params = JSONObject().put("cwd", cwd).put("pullRequest", refJson(effectiveRef)).apply(extra)
        return rpc(effectiveRef.environmentId, method, params, parse)
    }

    /** A pull request write. Every one needs source-control:write, so a read-only pairing is refused before it is sent. */
    private suspend fun prUnitRpc(ref: PullRequestRef, method: String, input: JSONObject): CoreValueResult<Unit> {
        val environmentId = resolveEffectivePrRef(ref, isWrite = true).environmentId
        hostState.awaitPermissions(listOf(environmentId))
        if (!hostState.grants(environmentId, PullRequestPairingScopes.SOURCE_CONTROL_WRITE)) {
            return CoreValueResult.Failure(PullRequestPairingScopes.READ_ONLY_MESSAGE, isUnavailable = false)
        }
        return prRpc(ref, method, { put("input", input) }, isWrite = true) { Unit }
    }

    override fun mayMovePullRequest(fromEnvironmentId: String, toEnvironmentId: String): Boolean =
        runtime.pullRequestRouting.allows(fromEnvironmentId, toEnvironmentId, isWrite = true)

    override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> {
        hostState.awaitPermissions(runtime.workspaceFlow.value.hosts.map { it.id })
        return CoreValueResult.Success(pullRequestEnvironments())
    }

    override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> {
        val allProjects = registeredProjects(environmentId)
        val requestedIds = when {
            !input.projectId.isNullOrBlank() -> listOf(input.projectId.trim())
            !input.projectIds.isNullOrEmpty() -> input.projectIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
            else -> null
        }
        val targets = mutableListOf<ProjectTarget>()
        val errors = mutableListOf<PullRequestListProjectError>()
        if (requestedIds == null) {
            targets.addAll(allProjects)
        } else {
            for (pid in requestedIds) {
                val found = allProjects.firstOrNull { it.id == pid }
                when {
                    found != null -> targets.add(found)
                    isAbsolutePath(pid) -> targets.add(ProjectTarget(pid, pid.substringAfterLast('/'), pid))
                    else -> errors.add(PullRequestListProjectError(pid, "Unknown project", "The project workspace root is unknown."))
                }
            }
        }
        if (targets.isEmpty()) {
            return CoreValueResult.Success(PullRequestListResult(emptyMap(), emptyList(), emptyList(), errors, false, emptyMap()))
        }

        val entries = mutableListOf<PullRequestListEntry>()
        val viewers = LinkedHashMap<String, String>()
        val providersByHost = LinkedHashMap<String, MutableSet<String>>()
        val providerKindByHost = LinkedHashMap<String, String>()
        val nextCursors = LinkedHashMap<String, String>()
        var truncated = false
        var firstFailure: CoreValueResult.Failure? = null
        var succeeded = 0

        val normalizedAuthor = input.filters?.author?.trim()?.takeIf(::isValidAuthorHandle)
        val flatLabels = input.filters?.labels?.flatten()?.map { it.trim() }
            ?.filter { it.isNotEmpty() && it.length <= 100 }?.distinct()?.take(10)?.takeIf { it.isNotEmpty() }

        for (target in targets) {
            val cursorObj = input.cursors?.get(target.id)?.let { runCatching { JSONObject(it) }.getOrNull() }
            val params = JSONObject().apply {
                put("cwd", target.workspaceRoot)
                put("state", input.state.wire)
                put("involvement", input.involvement?.wire ?: "all")
                put("limit", (input.limit ?: 50).coerceIn(1, 50))
                input.host?.trim()?.takeIf { it.isNotEmpty() }?.let { put("host", it) }
                input.query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) }
                normalizedAuthor?.let { put("author", it) }
                input.filters?.review?.let { put("review", it.wire) }
                input.filters?.checks?.let { put("checks", it.wire) }
                if (input.filters?.draft != null) put("draft", input.filters.draft.wire == "only")
                flatLabels?.let { put("labels", JSONArray(it)) }
                cursorObj?.let { put("cursor", it) }
            }
            when (val res = rpc(environmentId, "pull_request_list", params) { it }) {
                is CoreValueResult.Failure -> {
                    if (firstFailure == null) firstFailure = res
                    errors.add(PullRequestListProjectError(target.id, target.title, res.message))
                    // "Load more" asks this project for the same page again.
                    input.cursors?.get(target.id)?.let { nextCursors[target.id] = it }
                }
                is CoreValueResult.Success -> {
                    succeeded += 1
                    val payload = res.value.optJSONObject("pullRequestList") ?: res.value
                    val viewer = payload.optStrOrNull("viewer")
                    val payloadHost = payload.optStrOrNull("host")
                    if (viewer != null && payloadHost != null) viewers[payloadHost] = viewer
                    val arr = payload.optJSONArray("items") ?: payload.optJSONArray("entries") ?: payload.optJSONArray("pullRequests")
                    val seq = observedSeq.getAndIncrement()
                    arr.mapObjects { obj -> parseEntry(obj, payload, target.id, target.title) }.forEach { entry ->
                        entries.add(entry)
                        prStore.upsertListEntry(entry, seq)
                        providersByHost.getOrPut(entry.host) { LinkedHashSet() }.add(target.id)
                        providerKindByHost.putIfAbsent(entry.host, entry.provider)
                    }
                    if (payload.optBoolean("truncated", false)) truncated = true
                    val nextCursorStr = payload.optJSONObject("nextCursor")?.toString() ?: payload.optStrOrNull("nextCursor")
                    if (nextCursorStr != null) nextCursors[target.id] = nextCursorStr
                }
            }
        }
        if (succeeded == 0 && firstFailure != null && entries.isEmpty()) return firstFailure
        val providers = providersByHost.map { (host, projectIds) ->
            PullRequestProviderSummary(host, providerKindByHost[host] ?: inferProviderFromHost(host), true, projectIds.size, true, null, projectIds.toList())
        }
        return CoreValueResult.Success(PullRequestListResult(viewers, providers, entries, errors, truncated, nextCursors))
    }

    override suspend fun loadPullRequestListStats(environmentId: String, refs: List<PullRequestRef>): CoreValueResult<List<PullRequestDiffStat>> {
        if (refs.isEmpty()) return CoreValueResult.Success(emptyList())
        val stats = mutableListOf<PullRequestDiffStat>()
        for (ref in refs) {
            val res = prRpc(ref.copy(environmentId = environmentId), "pull_request_get", { put("includeDetail", false) }) { root ->
                val detailObj = root.optJSONObject("pullRequestDetail")
                val summaryObj = detailObj?.optJSONObject("summary") ?: root.optJSONObject("pullRequest") ?: detailObj ?: root
                val adds = summaryObj.optInt("additions", -1)
                val dels = summaryObj.optInt("deletions", -1)
                if (adds >= 0 && dels >= 0) PullRequestDiffStat(ref.projectId, ref.repository, ref.number, adds, dels, ref.host) else null
            }
            if (res is CoreValueResult.Success && res.value != null) stats.add(res.value)
        }
        return CoreValueResult.Success(stats)
    }

    override suspend fun loadPullRequestFilterOptions(environmentId: String, input: PullRequestFilterOptionsInput): CoreValueResult<PullRequestFilterOptions> {
        val cwd = input.projectId?.let { projectCwdOrNull(environmentId, it) }
            ?: input.projectIds?.firstNotNullOfOrNull { projectCwdOrNull(environmentId, it) }
            ?: registeredProjects(environmentId).firstOrNull()?.workspaceRoot
            ?: return CoreValueResult.Failure("Project workspace root is unavailable.", isUnavailable = false)
        val repos = input.repository?.trim()?.takeIf(::isValidRepositorySlug)?.let { listOf(it) }
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("relation", if (repos != null) "all" else "involved")
            put("state", "all")
            put("limit", 50)
            input.host?.trim()?.takeIf { it.isNotEmpty() }?.let { put("host", it) }
            repos?.let { put("repositories", JSONArray(it)) }
            input.query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) }
        }
        return rpc(environmentId, "pull_request_search", params) { root ->
            val payload = root.optJSONObject("pullRequestSearch") ?: root
            val explicitLabels = parseLabels(payload.optJSONArray("labels"))
            val explicitAuthors = parseActors(payload.optJSONArray("authors"))
            val itemsArr = payload.optJSONArray("items") ?: payload.optJSONArray("pullRequests")
            val labels = if (explicitLabels.isNotEmpty() || itemsArr == null) explicitLabels else {
                val seen = LinkedHashMap<String, PullRequestLabel>()
                itemsArr.mapObjects { item -> parseLabels(item.optJSONArray("labels")).forEach { seen.putIfAbsent(it.name.lowercase(), it) } }
                seen.values.toList()
            }
            val authors = if (explicitAuthors.isNotEmpty() || itemsArr == null) explicitAuthors else {
                val seen = LinkedHashMap<String, PullRequestActor>()
                itemsArr.mapObjects { item ->
                    item.optJSONObject("author")?.let(::parseActor)?.takeIf { it.login.isNotBlank() }?.let { seen.putIfAbsent(it.login.lowercase(), it) }
                }
                seen.values.toList()
            }
            PullRequestFilterOptions(labels, authors, payload.optBoolean("truncated", false))
        }
    }

    override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
        val effectiveRef = resolveEffectivePrRef(ref, isWrite = false)
        val detailRes = prRpc(effectiveRef, "pull_request_get", { put("includeDetail", true) }) { parseDetail(it, effectiveRef) }
        if (detailRes !is CoreValueResult.Success) return detailRes
        val capsRes = prRpc(effectiveRef, "pull_request_capabilities") { it.optJSONObject("pullRequestCapabilities") ?: it }
        val resolved = if (capsRes is CoreValueResult.Success) applyCapabilitiesPayload(detailRes.value, capsRes.value) else detailRes.value
        prStore.upsertDetailModel(resolved, observedSeq.getAndIncrement())
        return CoreValueResult.Success(resolved)
    }

    override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> =
        prRpc(ref, "pull_request_timeline", parse = ::parseActivity)

    override suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> {
        val detailChecks = prRpc(ref, "pull_request_get", { put("includeDetail", true); put("refresh", true) }) { root ->
            val detailObj = root.optJSONObject("pullRequestDetail") ?: root.optJSONObject("pullRequest") ?: root
            parseChecks(detailObj.optJSONArray("checks") ?: root.optJSONArray("checks"))
        }
        if (detailChecks is CoreValueResult.Success && detailChecks.value.isNotEmpty()) return detailChecks
        val workflowChecks = prRpc(ref, "pull_request_workflow_runs", { put("includeWorkflows", true) }) { root ->
            val payload = root.optJSONObject("pullRequestWorkflowRuns") ?: root.optJSONObject("pullRequestDetail") ?: root
            parseChecks(payload.optJSONArray("checks") ?: payload.optJSONArray("runs"))
        }
        return when {
            workflowChecks is CoreValueResult.Success && workflowChecks.value.isNotEmpty() -> workflowChecks
            detailChecks is CoreValueResult.Success -> detailChecks
            else -> workflowChecks
        }
    }

    override suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> =
        prRpc(ref, "pull_request_get", { put("includeDetail", true) }) { root ->
            val detail = root.optJSONObject("pullRequestDetail") ?: root.optJSONObject("pullRequest") ?: root
            val stackObj = detail.optJSONObject("stack") ?: root.optJSONObject("stack") ?: return@prRpc null
            val layers = stackObj.optJSONArray("layers").mapObjects { l ->
                PullRequestStack.Layer(
                    number = l.optInt("number"),
                    headBranch = l.optString("headBranch"),
                    state = parseState(l.optString("state")),
                    title = l.optString("title").ifBlank { null },
                    isDraft = l.optBoolean("isDraft", false),
                    headSha = l.optString("headSha").ifBlank { null },
                )
            }
            PullRequestStack(stackObj.optString("id"), stackObj.optInt("number", ref.number), stackObj.optString("url"), stackObj.optString("base", "main"), layers)
        }

    override suspend fun loadPullRequestReviewGuide(ref: PullRequestRef) =
        CoreValueResult.Success(PullRequestReviewGuideResult(null, null, null))

    override suspend fun generatePullRequestReviewGuide(ref: PullRequestRef) =
        CoreValueResult.Success(PullRequestReviewGuideResult(null, null, null))

    override suspend fun loadPullRequestThreadComments(ref: PullRequestRef, threadId: String, cursor: String) =
        when (val activity = loadPullRequestActivity(ref)) {
            is CoreValueResult.Failure -> activity
            is CoreValueResult.Success -> {
                val found = activity.value.conversationThreads.firstOrNull { it.id == threadId }
                CoreValueResult.Success(PullRequestThreadCommentsResult(found?.comments.orEmpty(), found?.nextCommentsCursor?.takeIf { it != cursor }))
            }
        }

    override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> =
        prRpc(
            input.ref,
            "pull_request_diff",
            {
                input.cursor?.takeIf { it.isNotBlank() }?.let { put("cursor", it) }
                input.commit?.takeIf { it.isNotBlank() }?.let { put("commit", it) }
                input.path?.takeIf { it.isNotBlank() }?.let { put("path", it) }
            },
        ) { root ->
            val payload = root.optJSONObject("pullRequestDiff") ?: root
            PullRequestDiffResult(
                patch = payload.optString("patch"),
                truncated = payload.optBoolean("truncated", false),
                nextCursor = payload.optStrOrNull("nextCursor"),
                revision = payload.optJSONObject("revision")?.let { PullRequestDiffRevision(it.optStrOrNull("baseSha"), it.optString("headSha")) },
            )
        }

    override suspend fun loadPullRequestFilesViewed(ref: PullRequestRef): CoreValueResult<PullRequestFilesViewedResult> =
        prRpc(ref, "pull_request_viewed_files") { root ->
            val payload = root.optJSONObject("pullRequestViewedFiles") ?: root
            val files = payload.optJSONArray("files").mapObjects { f ->
                val state = PullRequestFileViewedState.entries.firstOrNull { it.wire.equals(f.optString("state"), true) }
                    ?: if (f.optBoolean("viewed", false)) PullRequestFileViewedState.VIEWED else PullRequestFileViewedState.UNVIEWED
                PullRequestFileViewed(f.optString("path"), state)
            }
            PullRequestFilesViewedResult(files, payload.optBoolean("truncated", false))
        }

    override suspend fun setPullRequestFilesViewed(ref: PullRequestRef, files: List<PullRequestFileViewedChange>): CoreValueResult<Unit> {
        for (change in files) {
            val res = prUnitRpc(ref, "pull_request_set_file_viewed", JSONObject().put("path", change.path).put("viewed", change.viewed))
            if (res is CoreValueResult.Failure) return res
        }
        return CoreValueResult.Success(Unit)
    }

    override suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef): CoreValueResult<PullRequestChangeBreakdown?> =
        CoreValueResult.Success(null)

    override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> =
        prUnitRpc(
            input.ref,
            "pull_request_run_action",
            JSONObject().apply {
                put("action", input.action.wire)
                input.headSha?.takeIf { it.isNotBlank() }?.let { put("headSha", it) }
                input.mergeMethod?.let { put("mergeMethod", it.wire) }
                input.updateMethod?.let { put("updateMethod", it.wire) }
            },
        )

    override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> =
        updatePullRequestWithBase(input, baseBranch = null)

    internal suspend fun updatePullRequestWithBase(input: PullRequestUpdateInput, baseBranch: String?): CoreValueResult<Unit> =
        prUnitRpc(
            input.ref,
            "pull_request_update",
            JSONObject().apply {
                input.title?.let { put("title", it) }
                input.body?.let { put("body", it) }
                input.maintainerCanModify?.let { put("maintainerCanModify", it) }
                baseBranch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("baseRefName", it) }
            },
        )

    override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> =
        prUnitRpc(ref, "pull_request_comment", JSONObject().put("body", body))

    override suspend fun updatePullRequestComment(
        ref: PullRequestRef,
        commentId: String,
        kind: PullRequestEditableCommentKind,
        body: String,
    ): CoreValueResult<Unit> =
        prUnitRpc(ref, "pull_request_update_comment", JSONObject().put("commentId", commentId).put("kind", kind.wire).put("body", body))

    override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> {
        val commentsArr = JSONArray()
        for (draft in input.comments) {
            commentsArr.put(
                JSONObject().apply {
                    put("path", draft.path)
                    put("body", draft.body)
                    draft.oldPath?.takeIf { it.isNotBlank() }?.let { put("oldPath", it) }
                    put("position", reviewPositionJson(draft.position))
                    draft.startPosition?.let { put("startPosition", reviewPositionJson(it)) }
                },
            )
        }
        return prUnitRpc(
            input.ref,
            "pull_request_submit_review",
            JSONObject().apply {
                put("verdict", input.verdict.wire)
                put("body", input.body)
                put("comments", commentsArr)
                input.expectedHeadSha?.takeIf { it.isNotBlank() }?.let { put("expectedHeadSha", it) }
            },
        )
    }

    private fun reviewPositionJson(pos: PullRequestReviewPosition): JSONObject = when (pos) {
        is PullRequestReviewPosition.Added -> JSONObject().put("kind", "added").put("newLine", pos.newLine)
        is PullRequestReviewPosition.Deleted -> JSONObject().put("kind", "deleted").put("oldLine", pos.oldLine)
        is PullRequestReviewPosition.Context -> JSONObject().put("kind", "context").put("oldLine", pos.oldLine).put("newLine", pos.newLine).put("side", pos.side.wire)
    }

    override suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> =
        prUnitRpc(ref, "pull_request_reply_thread", JSONObject().put("threadId", threadId).put("body", body))

    override suspend fun setPullRequestThreadResolution(ref: PullRequestRef, threadId: String, resolved: Boolean): CoreValueResult<Unit> =
        prUnitRpc(ref, "pull_request_set_thread_resolution", JSONObject().put("threadId", threadId).put("resolved", resolved))

    override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> =
        prUnitRpc(
            input.ref,
            "pull_request_set_reaction",
            JSONObject().apply {
                put("content", input.content.wire)
                put("reacted", input.reacted)
                input.subjectId?.takeIf { it.isNotBlank() }?.let { put("subjectId", it) }
            },
        )

    override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> {
        if (ref != null) {
            return prRpc(ref.copy(environmentId = environmentId), "pull_request_get", { put("refresh", true) }) { Unit }
        }
        val projects = registeredProjects(environmentId)
        if (projects.isEmpty()) return CoreValueResult.Success(Unit)
        var lastError: CoreValueResult.Failure? = null
        var succeeded = 0
        for (project in projects) {
            val params = JSONObject().put("cwd", project.workspaceRoot).put("state", "all").put("involvement", "all").put("limit", 1).put("refresh", true)
            when (val res = unitRpc(environmentId, "pull_request_list", params)) {
                is CoreValueResult.Success -> succeeded += 1
                is CoreValueResult.Failure -> lastError = res
            }
        }
        return if (succeeded > 0 || lastError == null) CoreValueResult.Success(Unit) else lastError
    }

    override suspend fun loadPullRequestReviewerCandidates(ref: PullRequestRef, query: String?): CoreValueResult<PullRequestReviewerCandidateList> =
        prRpc(
            ref,
            "pull_request_reviewer_candidates",
            { put("input", JSONObject().apply { query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) } }) },
        ) { root ->
            val payload = root.optJSONObject("pullRequestReviewerCandidates") ?: root
            val list = payload.optJSONArray("candidates").mapObjects { c ->
                val kind = if (c.optString("kind").equals("team", true)) PullRequestReviewerKind.TEAM else PullRequestReviewerKind.USER
                PullRequestReviewerCandidate(
                    id = c.optString("id").ifBlank { c.optString("login") },
                    kind = kind,
                    login = c.optString("login"),
                    name = c.optString("name").ifBlank { null },
                    avatarUrl = c.optString("avatarUrl").ifBlank { null },
                    isRequested = c.optBoolean("isRequested", false),
                )
            }
            PullRequestReviewerCandidateList(list, payload.optBoolean("truncated", false))
        }

    override suspend fun requestPullRequestReviewers(ref: PullRequestRef, reviewers: List<PullRequestReviewerCandidate>, requested: Boolean): CoreValueResult<Unit> {
        val arr = JSONArray().apply { reviewers.forEach { put(JSONObject().put("id", it.id).put("kind", it.kind.wire)) } }
        return prUnitRpc(ref, "pull_request_request_reviewers", JSONObject().put("reviewers", arr).put("requested", requested))
    }

    override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> =
        prRpc(ref, "pull_request_label_candidates", { put("input", JSONObject()) }) { root ->
            val payload = root.optJSONObject("pullRequestLabelCandidates") ?: root
            val list = payload.optJSONArray("candidates").mapObjects { c ->
                PullRequestLabelCandidate(
                    name = c.optString("name"),
                    color = c.optString("color").ifBlank { null },
                    description = c.optString("description").ifBlank { null },
                    isApplied = c.optBoolean("isApplied", false),
                )
            }
            PullRequestLabelCandidateList(list, payload.optBoolean("truncated", false))
        }

    override suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> =
        prUnitRpc(ref, "pull_request_set_labels", JSONObject().put("labels", JSONArray(labels)).put("applied", applied))

    override suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> =
        prRpc(ref, "pull_request_linked_threads") { root ->
            val payload = root.optJSONObject("pullRequestLinkedThreads") ?: root
            payload.optJSONArray("threads").mapObjects { t ->
                PullRequestLinkedThread(
                    id = t.optString("id"),
                    projectId = t.optString("projectId", ref.projectId),
                    title = t.optString("title"),
                    archivedAt = t.optStrOrNull("archivedAt"),
                    settled = t.optBoolean("settled", false),
                )
            }
        }

    internal suspend fun runForgeAction(ref: PullRequestRef, action: PullRequestForgeAction): CoreValueResult<Unit> =
        prUnitRpc(ref, "pull_request_run_action", action.toWire())

    /** A read whose answer LivePullRequestWorkflowCalls.kt understands. */
    internal suspend fun <T> readPullRequest(ref: PullRequestRef, method: String, extra: JSONObject, parse: (JSONObject) -> T): CoreValueResult<T> =
        prRpc(ref, method, { extra.keys().forEach { put(it, extra.get(it)) } }, parse = parse)

    internal suspend fun loadPullRequestCheckLog(ref: PullRequestRef, checkUrl: String): CoreValueResult<PullRequestCheckLogResult> =
        prRpc(ref, "pull_request_check_log", { put("checkUrl", checkUrl) }) { root ->
            val payload = root.optJSONObject("pullRequestCheckLog") ?: root
            PullRequestCheckLogResult(payload.optStrOrNull("log"), payload.optStrOrNull("detail"))
        }

    internal suspend fun loadPullRequestAssigneeCandidates(ref: PullRequestRef, query: String? = null): CoreValueResult<PullRequestAssigneeCandidateList> =
        prRpc(ref, "pull_request_assignee_candidates", { put("input", JSONObject().apply { query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) } }) }) { root ->
            val p = root.optJSONObject("pullRequestAssigneeCandidates") ?: root
            val list = p.optJSONArray("candidates").mapObjects { c ->
                PullRequestAssigneeCandidate(c.optString("id").ifBlank { c.optString("login") }, c.optString("login"), c.optStrOrNull("name"), c.optStrOrNull("avatarUrl"), c.optBoolean("isAssigned", false))
            }
            PullRequestAssigneeCandidateList(list, p.optBoolean("truncated", false))
        }

    internal suspend fun loadPullRequestBaseCandidates(ref: PullRequestRef): CoreValueResult<List<String>> =
        prRpc(ref, "pull_request_base_candidates", { put("input", JSONObject()) }) { root ->
            val arr = root.optJSONArray("pullRequestBaseCandidates") ?: root.optJSONObject("pullRequestBaseCandidates")?.optJSONArray("branches") ?: return@prRpc emptyList()
            buildList(arr.length()) { for (i in 0 until arr.length()) arr.optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add) }
        }

    internal suspend fun loadPullRequestMilestoneCandidates(ref: PullRequestRef, query: String? = null): CoreValueResult<PullRequestMilestoneCandidateList> =
        prRpc(ref, "pull_request_milestone_candidates", { put("input", JSONObject().apply { query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) } }) }) { root ->
            val p = root.optJSONObject("pullRequestMilestoneCandidates") ?: root
            val list = p.optJSONArray("candidates").mapObjects { c ->
                c.optInt("number", 0).takeIf { it > 0 }?.let { PullRequestMilestoneCandidate(it, c.optString("title"), c.optStrOrNull("description"), c.optStrOrNull("dueOn"), c.optBoolean("isCurrent", false)) }
            }.filterNotNull()
            PullRequestMilestoneCandidateList(list, p.optBoolean("truncated", false))
        }

    internal suspend fun setPullRequestAssignees(ref: PullRequestRef, assignees: List<String>, assigned: Boolean): CoreValueResult<Unit> =
        prUnitRpc(ref, "pull_request_set_assignees", JSONObject().put("assignees", JSONArray(assignees)).put("assigned", assigned))

    internal suspend fun setPullRequestMilestone(ref: PullRequestRef, milestoneNumber: Int?): CoreValueResult<Unit> {
        if (milestoneNumber != null && milestoneNumber <= 0) {
            return CoreValueResult.Failure("Milestone number must be positive.", isUnavailable = false)
        }
        val inputObj = JSONObject().put("milestone", milestoneNumber ?: JSONObject.NULL)
        return prUnitRpc(ref, "pull_request_set_milestone", inputObj)
    }

    override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> {
        val (targetEnvId, rawTid) = decodeThreadId(environmentId, threadId)
        val fallbackProjectId = resolveThreadProjectId(targetEnvId, rawTid)
        val cardWatches = hostState.threadCard(targetEnvId, rawTid)?.let(::cardPullRequestWatches).orEmpty()
        return rpc(targetEnvId, "thread_pull_request", JSONObject().put("threadId", rawTid)) { root ->
            val payload = root.optJSONObject("threadPullRequest") ?: root
            val arr = payload.optJSONArray("pullRequests")
                ?: payload.optJSONArray("links")
                ?: payload.optJSONObject("pullRequest")?.let { JSONArray().put(it) }
            arr.mapObjects { l ->
                val snapObj = l.optJSONObject("snapshot")
                val src = snapObj ?: l
                val snapshot = if (snapObj != null || src.optString("title").isNotBlank() || src.has("state")) {
                    ThreadPullRequestSnapshot(
                        title = src.optString("title"),
                        state = parseState(src.optString("state")),
                        isDraft = src.optBoolean("isDraft", false),
                        author = src.optJSONObject("author")?.let(::parseActor),
                        additions = src.optInt("additions", 0),
                        deletions = src.optInt("deletions", 0),
                        updatedAt = src.optStrOrNull("updatedAt"),
                        checksState = parseChecksState(src.optString("checksState")),
                        reviewDecision = parseReviewDecision(src.optString("reviewDecision")),
                        mergeability = parseMergeability(src.optString("mergeability")),
                    )
                } else {
                    null
                }
                val host = l.optString("host").ifBlank { "github.com" }
                val answeredWatch = listOf(l, src).firstOrNull { it.has("watching") && !it.isNull("watching") }?.optBoolean("watching")
                val identity = PullRequestIdentity.of(host, l.optString("repository"), l.optInt("number"))
                ThreadPullRequestLink(
                    url = l.optString("url"),
                    provider = l.optString("provider").ifBlank { inferProviderFromHost(host) },
                    repository = l.optString("repository"),
                    number = l.optInt("number"),
                    projectId = l.optStrOrNull("projectId") ?: fallbackProjectId,
                    source = when (l.optString("source").lowercase()) {
                        "stack" -> ThreadPullRequestLinkSource.STACK
                        "detected", "branch" -> ThreadPullRequestLinkSource.DETECTED
                        else -> ThreadPullRequestLinkSource.MANUAL
                    },
                    watching = watchStates.resolve(HostScopedThreadId.format(targetEnvId, rawTid), identity, answeredWatch, cardWatches),
                    snapshot = snapshot,
                )
            }
        }
    }

    private fun resolveThreadProjectId(environmentId: String, rawThreadId: String): String? {
        val scoped = HostScopedThreadId.format(environmentId, rawThreadId)
        val thread = runtime.workspaceFlow.value.threads.firstOrNull {
            it.id == scoped || (it.environmentId == environmentId && HostScopedThreadId.parse(it.id, environmentId).threadId == rawThreadId)
        }
        val projects = registeredProjects(environmentId)
        (thread?.workspaceRoot ?: thread?.threadCwd)?.trim()?.takeIf { it.isNotEmpty() }?.let { root ->
            projects.firstOrNull { it.workspaceRoot == root }?.id?.let { return it }
        }
        thread?.projectName?.takeIf { it.isNotBlank() }?.let { name ->
            projects.firstOrNull { it.title == name }?.id?.let { return it }
        }
        return projects.firstOrNull()?.id
    }

    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> =
        CoreValueResult.Failure("Linking pull requests manually is only available on the computer hosting GOAT.", isUnavailable = false)

    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> =
        CoreValueResult.Failure("Unlinking pull requests manually is only available on the computer hosting GOAT.", isUnavailable = false)

    override suspend fun setThreadPullRequestWatch(environmentId: String, threadId: String, url: String, watching: Boolean): CoreValueResult<Unit> {
        val (targetEnvId, rawTid) = decodeThreadId(environmentId, threadId)
        val parsedRef = parsePrRefFromUrl(url)
            ?: return CoreValueResult.Failure("Pull request URL is invalid.", isUnavailable = false)
        val params = JSONObject().put("threadId", rawTid).put("url", url.trim()).put("pullRequest", parsedRef).put("watching", watching)
        return unitRpc(targetEnvId, "watch_thread_pull_request", params).also { result ->
            if (result is CoreValueResult.Success) {
                val identity = PullRequestIdentity.of(parsedRef.getString("host"), parsedRef.getString("repository"), parsedRef.getInt("number"))
                watchStates.accept(HostScopedThreadId.format(targetEnvId, rawTid), identity, watching)
            }
        }
    }

    internal fun parsePrRefFromUrl(input: String): JSONObject? {
        val trimmed = input.trim()
        if (!trimmed.startsWith("https://", ignoreCase = true)) return null
        val match = PR_URL_REGEX.find(trimmed) ?: return null
        val host = match.groupValues[1].trim()
        val repository = match.groupValues[2].trim().trimEnd('/')
        val number = match.groupValues[3].toIntOrNull() ?: return null
        if (host.isEmpty() || !isValidRepositorySlug(repository) || number <= 0) return null
        return JSONObject().put("host", host).put("repository", repository).put("number", number)
    }

    companion object {
        private const val REMOTE_THREAD_PREFIX = "goat2-remote:"
        private val PR_URL_REGEX =
            Regex("""^https://([^/]+)/(.+?)/(?:-/)?(?:pull|merge_requests)/(\d+)(?:[/?#].*)?$""", RegexOption.IGNORE_CASE)
    }
}
