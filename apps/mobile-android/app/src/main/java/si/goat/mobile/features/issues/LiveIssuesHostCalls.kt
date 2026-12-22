package si.goat.mobile.features.issues

import java.net.URLDecoder
import java.util.Locale
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/**
 * Live phone-allowed Forge Issues client (`issue_search`, `issue_get`, `issue_comments`, `issue_write`).
 * Strictly conforms to `crates/goat2-contracts/src/forge/issues.rs`, `forge_issue_write.rs`, and
 * `ws_remote/remote_panel/forge_panel.rs` (including remote machine routing & closed input guards).
 */
internal class LiveIssuesHostCalls(
    private val runtime: LiveGoatCoreClientRuntime,
) : IssuesHostCalls {

    private data class IssueRoute(
        val transportEnv: String,
        val machineRef: JSONObject?,
        val rawThreadId: String?,
    )

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun isAbsolutePath(path: String): Boolean {
        val p = path.trim()
        return p.isNotEmpty() && p != "." &&
            (p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && (p[2] == '\\' || p[2] == '/')))
    }

    private fun isValidHost(raw: String): Boolean =
        raw.isNotEmpty() && raw.trim() == raw && raw.length <= 255 &&
            !raw.any(Char::isISOControl) && raw.none { it in INVALID_HOST_CHARS }

    private fun isValidRepoSlug(raw: String): Boolean {
        if (raw.isEmpty() || raw.length > 512 || raw.any(Char::isISOControl)) return false
        val parts = raw.split('/')
        return parts.size >= 2 && parts.all { p ->
            p.isNotEmpty() && p != "." && p != ".." && p == p.trim() && !p.any(Char::isWhitespace)
        }
    }

    private fun isValidBoundedIdentifier(raw: String?, maxUtf16: Int): Boolean =
        raw != null && raw.isNotEmpty() && raw == raw.trim() && raw.length <= maxUtf16 && !raw.any(Char::isISOControl)

    private fun resolveRoute(environmentId: String, threadId: String?): IssueRoute {
        val parsed = threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.parse(it, environmentId) }
        var targetEnv = parsed?.environmentId?.ifBlank { null } ?: environmentId
        var remoteNodeId: String? = null
        var rawTid = parsed?.threadId?.takeIf { it.isNotBlank() }
        if (rawTid != null && rawTid.startsWith(REMOTE_THREAD_PREFIX)) {
            val rest = rawTid.removePrefix(REMOTE_THREAD_PREFIX)
            val sep = rest.indexOf(':')
            if (sep in 1 until rest.lastIndex) {
                val decodedNode = runCatching { URLDecoder.decode(rest.substring(0, sep), "UTF-8") }
                    .getOrDefault(rest.substring(0, sep)).trim()
                val innerTid = rest.substring(sep + 1)
                if (decodedNode.isNotEmpty() && innerTid.isNotEmpty()) {
                    remoteNodeId = decodedNode
                    rawTid = innerTid
                    if (targetEnv.isBlank()) targetEnv = decodedNode
                }
            }
        }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(targetEnv, remoteNodeId)
        return IssueRoute(transportEnv ?: targetEnv, machineRef, rawTid)
    }

    private fun validateBaseArgs(cwd: String, route: IssueRoute): CoreValueResult.Failure? {
        val cleanCwd = cwd.trim()
        if (cleanCwd.isEmpty()) {
            return CoreValueResult.Failure("Workspace path is required for issue requests.", isUnavailable = false)
        }
        if (route.machineRef != null && route.rawThreadId == null) {
            return CoreValueResult.Failure(
                "Remote issue requests require a thread context on the target machine.",
                isUnavailable = true,
                errorCode = "invalid_request",
            )
        }
        if (route.machineRef != null && !isAbsolutePath(cleanCwd)) {
            return CoreValueResult.Failure(
                "Remote issue workspace path must be absolute.",
                isUnavailable = true,
                errorCode = "not_available",
            )
        }
        return null
    }

    private fun issueRefJson(issue: IssueRef, forceNumberOne: Boolean = false): Pair<JSONObject?, CoreValueResult.Failure?> {
        val host = issue.host
        val repo = issue.repository
        val num = if (forceNumberOne) 1 else issue.number
        if (!isValidHost(host)) {
            return null to CoreValueResult.Failure("Issue host is invalid.", isUnavailable = false, errorCode = "invalid_request")
        }
        if (!isValidRepoSlug(repo)) {
            return null to CoreValueResult.Failure("Issue repository must be in owner/repo format.", isUnavailable = false, errorCode = "invalid_request")
        }
        if (num <= 0) {
            return null to CoreValueResult.Failure("Issue number must be positive.", isUnavailable = false, errorCode = "invalid_request")
        }
        return JSONObject().put("host", host).put("repository", repo).put("number", num) to null
    }

    private suspend inline fun <T> callIssueRpc(
        route: IssueRoute,
        method: String,
        params: JSONObject,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        route.rawThreadId?.let { params.put("threadId", it) }
        route.machineRef?.let { params.put("machine", it) }
        return when (val res = runtime.performCanonicalRpc(route.transportEnv, method, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
            )
        }
    }

    override suspend fun searchIssues(
        environmentId: String,
        cwd: String,
        input: IssueSearchInput,
        threadId: String?,
    ): CoreValueResult<IssueSearchPage> {
        val route = resolveRoute(environmentId, threadId)
        validateBaseArgs(cwd, route)?.let { return it }
        if (input.page !in 1..34) {
            return CoreValueResult.Failure("Issue search page must be between 1 and 34.", isUnavailable = false, errorCode = "invalid_request")
        }
        if (input.offset != null && input.offset !in 0..29) {
            return CoreValueResult.Failure("Issue search offset must be between 0 and 29.", isUnavailable = false, errorCode = "invalid_request")
        }
        val query = input.query.trim()
        if (query.length > 256 || query.any(Char::isISOControl)) {
            return CoreValueResult.Failure("Issue search query is invalid.", isUnavailable = false, errorCode = "invalid_request")
        }
        if (input.labels.size > 10) {
            return CoreValueResult.Failure("At most 10 search labels are allowed.", isUnavailable = false, errorCode = "invalid_request")
        }
        val cleanedLabels = ArrayList<String>(input.labels.size)
        for (rawLabel in input.labels) {
            val label = rawLabel.trim()
            if (label.isEmpty() || label.length > 100 || label.any(Char::isISOControl)) {
                return CoreValueResult.Failure("Invalid issue search label.", isUnavailable = false, errorCode = "invalid_request")
            }
            cleanedLabels.add(label)
        }
        if (input.createdSince == null) {
            if (input.expectedAccountId != null || input.expectedHost != null || input.expectedRepository != null) {
                return CoreValueResult.Failure(
                    "Reconciliation expectations require createdSince.",
                    isUnavailable = false,
                    errorCode = "invalid_request",
                )
            }
        } else {
            val validReconcile = CREATED_SINCE_REGEX.matches(input.createdSince) &&
                input.state == IssueState.OPEN &&
                input.page == 1 &&
                input.offset == null &&
                query.isEmpty() &&
                cleanedLabels.isEmpty() &&
                !input.assignedToMe &&
                isValidBoundedIdentifier(input.expectedAccountId, 512) &&
                isValidBoundedIdentifier(input.expectedHost, 255) &&
                isValidBoundedIdentifier(input.expectedRepository, 512)
            if (!validReconcile) {
                return CoreValueResult.Failure(
                    "Invalid createdSince reconciliation search input.",
                    isUnavailable = false,
                    errorCode = "invalid_request",
                )
            }
        }
        val inputJson = JSONObject().apply {
            put("state", input.state.wire)
            put("query", query)
            put("labels", JSONArray(cleanedLabels))
            put("assignedToMe", input.assignedToMe)
            put("page", input.page)
            input.offset?.let { put("offset", it) }
            input.createdSince?.let { put("createdSince", it) }
            input.expectedAccountId?.let { put("expectedAccountId", it) }
            input.expectedHost?.let { put("expectedHost", it) }
            input.expectedRepository?.let { put("expectedRepository", it) }
        }
        val params = JSONObject().put("cwd", cwd.trim()).put("input", inputJson)
        return callIssueRpc(route, METHOD_ISSUE_SEARCH, params, ::parseSearchPage)
    }

    override suspend fun getIssue(
        environmentId: String,
        cwd: String,
        issue: IssueRef,
        threadId: String?,
    ): CoreValueResult<IssueDetail> {
        val route = resolveRoute(environmentId, threadId)
        validateBaseArgs(cwd, route)?.let { return it }
        val (refObj, refErr) = issueRefJson(issue)
        if (refErr != null) return refErr
        val params = JSONObject().put("cwd", cwd.trim()).put("issue", refObj!!)
        return callIssueRpc(route, METHOD_ISSUE_GET, params) { root -> parseIssueDetail(root, issue) }
    }

    override suspend fun listIssueComments(
        environmentId: String,
        cwd: String,
        issue: IssueRef,
        page: Int,
        threadId: String?,
    ): CoreValueResult<IssueCommentPage> {
        val route = resolveRoute(environmentId, threadId)
        validateBaseArgs(cwd, route)?.let { return it }
        if (page !in 0..15000) {
            return CoreValueResult.Failure("Issue comment page must be between 0 and 15000.", isUnavailable = false)
        }
        val (refObj, refErr) = issueRefJson(issue)
        if (refErr != null) return refErr
        val params = JSONObject().put("cwd", cwd.trim()).put("issue", refObj!!).put("page", page)
        return callIssueRpc(route, METHOD_ISSUE_COMMENTS, params, ::parseCommentPage)
    }

    override suspend fun writeIssue(
        environmentId: String,
        cwd: String,
        issue: IssueRef,
        input: IssueWriteInput,
        expectedAccountId: String?,
        threadId: String?,
    ): CoreValueResult<IssueWriteResult> {
        val route = resolveRoute(environmentId, threadId)
        validateBaseArgs(cwd, route)?.let { return it }
        if (expectedAccountId != null && !isValidBoundedIdentifier(expectedAccountId, 512)) {
            return CoreValueResult.Failure(
                "expectedAccountId must be 1..512 trimmed non-control characters.",
                isUnavailable = false,
                errorCode = "invalid_request",
            )
        }
        if (input !is IssueWriteInput.Capabilities && expectedAccountId == null) {
            return CoreValueResult.Failure(
                "Issue write requires expectedAccountId from capabilities.",
                isUnavailable = false,
                errorCode = "invalid_request",
            )
        }
        val (inputObj, inputErr) = serializeWriteInput(input)
        if (inputErr != null) return inputErr
        val forcePlaceholderNumber = input is IssueWriteInput.Create
        val (refObj, refErr) = issueRefJson(issue, forceNumberOne = forcePlaceholderNumber)
        if (refErr != null) return refErr
        val params = JSONObject().apply {
            put("cwd", cwd.trim())
            put("issue", refObj!!)
            put("input", inputObj!!)
            if (expectedAccountId != null && input !is IssueWriteInput.Capabilities) {
                put("expectedAccountId", expectedAccountId)
            }
        }
        return callIssueRpc(route, METHOD_ISSUE_WRITE, params, ::parseWriteResult)
    }

    private fun validateNameList(values: List<String>?, maxLen: Int, field: String): Pair<JSONArray?, CoreValueResult.Failure?> {
        if (values == null) return null to null
        if (values.size > 30) {
            return null to CoreValueResult.Failure("At most 30 $field are allowed.", isUnavailable = false)
        }
        val seen = HashSet<String>()
        val arr = JSONArray()
        for (raw in values) {
            val trimmed = raw.trim()
            if (trimmed.isEmpty() || trimmed.length > maxLen || trimmed.any(Char::isISOControl)) {
                return null to CoreValueResult.Failure("Invalid entry in $field.", isUnavailable = false)
            }
            if (!seen.add(trimmed.lowercase(Locale.ROOT))) continue
            arr.put(trimmed)
        }
        return arr to null
    }

    private fun serializeWriteInput(input: IssueWriteInput): Pair<JSONObject?, CoreValueResult.Failure?> {
        return when (input) {
            IssueWriteInput.Capabilities -> JSONObject().put("kind", "capabilities") to null
            is IssueWriteInput.Candidates -> {
                val q = input.query?.trim()?.takeIf { it.isNotEmpty() }
                if (q != null && q.length > 100) {
                    null to CoreValueResult.Failure("Candidate query exceeds 100 characters.", isUnavailable = false)
                } else {
                    JSONObject().put("kind", "candidates").apply { q?.let { put("query", it) } } to null
                }
            }
            is IssueWriteInput.Create -> {
                val title = input.title.trim()
                if (title.isEmpty() || title.length > 1024) {
                    return null to CoreValueResult.Failure("Issue title must be 1..1024 characters.", isUnavailable = false)
                }
                if (input.body.length > 65536) {
                    return null to CoreValueResult.Failure("Issue body exceeds 65536 characters.", isUnavailable = false)
                }
                val (labelsArr, labelsErr) = validateNameList(input.labels, 256, "labels")
                if (labelsErr != null) return null to labelsErr
                val (assigneesArr, assigneesErr) = validateNameList(input.assignees, 100, "assignees")
                if (assigneesErr != null) return null to assigneesErr
                JSONObject().apply {
                    put("kind", "create")
                    put("title", title)
                    put("body", input.body)
                    labelsArr?.let { put("labels", it) }
                    assigneesArr?.let { put("assignees", it) }
                } to null
            }
            is IssueWriteInput.Comment -> {
                if (input.body.trim().isEmpty() || input.body.length > 65536) {
                    null to CoreValueResult.Failure("Comment body must be 1..65536 characters.", isUnavailable = false)
                } else {
                    JSONObject().put("kind", "comment").put("body", input.body) to null
                }
            }
            is IssueWriteInput.Update -> {
                if (input.title == null && input.body == null && input.labels == null && input.assignees == null) {
                    return null to CoreValueResult.Failure("At least one issue field must be updated.", isUnavailable = false)
                }
                val title = input.title?.trim()
                if (title != null && (title.isEmpty() || title.length > 1024)) {
                    return null to CoreValueResult.Failure("Issue title must be 1..1024 characters.", isUnavailable = false)
                }
                if (input.body != null && input.body.length > 65536) {
                    return null to CoreValueResult.Failure("Issue body exceeds 65536 characters.", isUnavailable = false)
                }
                val (labelsArr, labelsErr) = validateNameList(input.labels, 256, "labels")
                if (labelsErr != null) return null to labelsErr
                val (assigneesArr, assigneesErr) = validateNameList(input.assignees, 100, "assignees")
                if (assigneesErr != null) return null to assigneesErr
                JSONObject().apply {
                    put("kind", "update")
                    title?.let { put("title", it) }
                    input.body?.let { put("body", it) }
                    labelsArr?.let { put("labels", it) }
                    assigneesArr?.let { put("assignees", it) }
                } to null
            }
            is IssueWriteInput.State -> {
                val validPair = when (input.state) {
                    IssueState.OPEN -> input.stateReason == null || input.stateReason == IssueStateReason.REOPENED
                    IssueState.CLOSED -> input.stateReason == null ||
                        input.stateReason == IssueStateReason.COMPLETED ||
                        input.stateReason == IssueStateReason.NOT_PLANNED
                }
                if (!validPair) {
                    null to CoreValueResult.Failure("Invalid issue state and reason combination.", isUnavailable = false)
                } else {
                    JSONObject().apply {
                        put("kind", "state")
                        put("state", input.state.wire)
                        input.stateReason?.let { put("stateReason", it.wire) }
                    } to null
                }
            }
        }
    }

    private fun parseActor(obj: JSONObject?): IssueActor? {
        if (obj == null) return null
        val login = obj.optString("login").trim()
        if (login.isEmpty()) return null
        return IssueActor(
            login = login,
            name = obj.optNullable("name"),
            avatarUrl = obj.optNullable("avatarUrl"),
        )
    }

    private fun parseLabels(arr: JSONArray?): List<IssueLabel> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val name = obj.optString("name").trim()
                if (name.isNotEmpty()) add(IssueLabel(name = name, color = obj.optString("color", "6e7681")))
            }
        }
    }

    private fun parseActors(arr: JSONArray?): List<IssueActor> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) parseActor(arr.optJSONObject(i))?.let(::add)
        }
    }

    private fun parseSearchPage(root: JSONObject): IssueSearchPage {
        val payload = root.optJSONObject("issueSearch") ?: root
        val arr = payload.optJSONArray("items")
        val items = buildList(arr?.length() ?: 0) {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val number = obj.optInt("number", 0)
                    if (number <= 0) continue
                    add(
                        IssueListItem(
                            host = obj.optString("host", "github.com"),
                            repository = obj.optString("repository"),
                            number = number,
                            url = obj.optString("url"),
                            title = obj.optString("title"),
                            state = IssueState.fromWire(obj.optString("state")),
                            stateReason = obj.optNullable("stateReason"),
                            commentCount = obj.optInt("commentCount", 0),
                            author = parseActor(obj.optJSONObject("author")),
                            labels = parseLabels(obj.optJSONArray("labels")),
                            assignees = parseActors(obj.optJSONArray("assignees")),
                            updatedAt = obj.optString("updatedAt"),
                        ),
                    )
                }
            }
        }
        return IssueSearchPage(
            items = items,
            hasMore = payload.optBoolean("hasMore", false),
            incomplete = payload.optBoolean("incomplete", false),
            nextPage = payload.optPositiveInt("nextPage"),
            nextOffset = if (payload.has("nextOffset") && !payload.isNull("nextOffset")) payload.optInt("nextOffset") else null,
        )
    }

    private fun parseIssueDetail(root: JSONObject, fallbackRef: IssueRef): IssueDetail {
        val obj = root.optJSONObject("issue") ?: root
        return IssueDetail(
            host = obj.optString("host").ifBlank { fallbackRef.host },
            repository = obj.optString("repository").ifBlank { fallbackRef.repository },
            number = obj.optInt("number", fallbackRef.number).takeIf { it > 0 } ?: fallbackRef.number,
            url = obj.optString("url"),
            title = obj.optString("title"),
            state = IssueState.fromWire(obj.optString("state")),
            stateReason = obj.optNullable("stateReason"),
            body = obj.optString("body"),
            commentCount = obj.optInt("commentCount", 0),
            author = parseActor(obj.optJSONObject("author")),
            labels = parseLabels(obj.optJSONArray("labels")),
            assignees = parseActors(obj.optJSONArray("assignees")),
            bodyTruncated = obj.optBoolean("bodyTruncated", false),
        )
    }

    private fun parseCommentPage(root: JSONObject): IssueCommentPage {
        val payload = root.optJSONObject("issueComments") ?: root
        val arr = payload.optJSONArray("items")
        val items = buildList(arr?.length() ?: 0) {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    add(
                        IssueComment(
                            id = obj.optLong("id", 0L),
                            url = obj.optString("url"),
                            body = obj.optString("body"),
                            createdAt = obj.optString("createdAt"),
                            author = parseActor(obj.optJSONObject("author")),
                            truncated = obj.optBoolean("truncated", false),
                        ),
                    )
                }
            }
        }
        return IssueCommentPage(
            items = items,
            hasOlder = payload.optBoolean("hasOlder", false),
            page = payload.optPositiveInt("page"),
        )
    }

    private fun parseWriteResult(root: JSONObject): IssueWriteResult {
        val payload = root.optJSONObject("issueWrite") ?: root
        return when (payload.optString("kind").trim().lowercase(Locale.ROOT)) {
            "capabilities" -> IssueWriteResult.Capabilities(
                accountId = payload.optString("accountId"),
                create = payload.optBoolean("create", false),
                comment = payload.optBoolean("comment", false),
                update = payload.optBoolean("update", false),
                close = payload.optBoolean("close", false),
                reopen = payload.optBoolean("reopen", false),
                metadata = payload.optBoolean("metadata", false),
            )
            "candidates" -> IssueWriteResult.Candidates(
                labels = payload.optJSONArray("labels").toStringList(),
                assignees = payload.optJSONArray("assignees").toStringList(),
                truncated = payload.optBoolean("truncated", false),
            )
            "created" -> IssueWriteResult.Created(
                number = payload.optInt("number", 0),
                url = payload.optString("url"),
            )
            else -> IssueWriteResult.Applied
        }
    }

    private fun JSONObject.optNullable(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key).trim().takeIf { it.isNotEmpty() }

    private fun JSONObject.optPositiveInt(key: String): Int? =
        if (!has(key) || isNull(key)) null else optInt(key, -1).takeIf { it > 0 }

    private fun JSONArray?.toStringList(): List<String> {
        if (this == null) return emptyList()
        return buildList(length()) {
            for (i in 0 until length()) optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add)
        }
    }

    companion object {
        private const val REMOTE_THREAD_PREFIX = "goat2-remote:"
        private val INVALID_HOST_CHARS = setOf('/', '@', '?', '#', '\\')
        private val CREATED_SINCE_REGEX = Regex("""^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$""")
        const val METHOD_ISSUE_SEARCH = "issue_search"
        const val METHOD_ISSUE_GET = "issue_get"
        const val METHOD_ISSUE_COMMENTS = "issue_comments"
        const val METHOD_ISSUE_WRITE = "issue_write"
    }
}
