package si.goat.mobile.navigation

import si.goat.mobile.features.threads.detail.threadLinkPrompt
import java.net.URLDecoder
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface

/** Matches a link path against the RN `linking` patterns in [GoatRouteName.linkingPath]. */
internal object GoatLinkMatcher {
    data class Match(val name: GoatRouteName, val params: Map<String, String>, val pattern: String)

    /** The best match: the pattern with the most literal segments wins, like React Navigation's ranking. */
    fun match(segments: List<String>): Match? {
        var best: Match? = null
        var bestLiterals = -1
        for (name in GoatRouteName.entries) {
            val patterns = listOfNotNull(name.linkingPath) + name.linkingAliases
            for (pattern in patterns) {
                val params = bind(pattern, segments) ?: continue
                val literals = pattern.split("/").count { !it.startsWith(":") }
                if (literals > bestLiterals) {
                    best = Match(name, params, pattern)
                    bestLiterals = literals
                }
            }
        }
        return best
    }

    /** Binds `:name`, `:name?` (optional) and `:name*` (rest of the path) segments. */
    fun bind(pattern: String, segments: List<String>): Map<String, String>? {
        val params = HashMap<String, String>()
        var index = 0
        for (part in pattern.split("/")) {
            if (part.startsWith(":")) {
                var key = part.drop(1)
                if (key.endsWith("*")) {
                    val rest = segments.drop(index).joinToString("/")
                    if (rest.isEmpty()) return null
                    params[key.dropLast(1)] = decodePathSegment(rest)
                    return params
                }
                val optional = key.endsWith("?")
                if (optional) key = key.dropLast(1)
                if (index < segments.size && segments[index].isNotEmpty()) {
                    params[key] = decodePathSegment(segments[index])
                    index += 1
                } else if (!optional) {
                    return null
                }
            } else {
                if (index >= segments.size || segments[index] != part) return null
                index += 1
            }
        }
        return if (index == segments.size) params else null
    }

    /** The typed route for a match, or null when a required typed param is missing or invalid. */
    fun route(match: Match, query: Map<String, String>): GoatRoute? {
        val p = match.params
        val bag = GoatRouteParams(query)
        fun ref(): GoatThreadRef? {
            val environmentId = p["environmentId"] ?: return null
            val threadId = p["threadId"] ?: return null
            return GoatThreadRef(environmentId, threadId)
        }
        fun scope(): GoatFilesScope? = ref()?.let {
            GoatFilesScope(it.environmentId, it.threadId, query["projectId"], query["cwd"], query["projectName"], query["machineId"])
        }
        return when (match.name) {
            GoatRouteName.ArtifactViewer -> {
                val environmentId = p["environmentId"]?.trim()?.takeIf { it.isNotEmpty() } ?: return null
                val artifactId = p["artifactId"]?.trim()?.takeIf { it.isNotEmpty() } ?: return null
                val values = LinkedHashMap<String, String>(query)
                values["environmentId"] = environmentId
                values["artifactId"] = artifactId
                // Without a name in the link the viewer looks the machine up. Its id is no name to show.
                if (values["machineLabel"].isNullOrBlank()) values.remove("machineLabel")
                GoatRoute.ArtifactViewer(GoatRouteParams(values))
            }
            GoatRouteName.MediaStudio -> p["environmentId"]?.let { GoatRoute.MediaStudio(it) }
            GoatRouteName.Notes -> GoatRoute.Notes
            GoatRouteName.Note -> {
                val environmentId = p["environmentId"] ?: return null
                GoatRoute.Note(environmentId, p["path"] ?: return null)
            }
            GoatRouteName.Decisions -> GoatRoute.Decisions
            GoatRouteName.PullRequests -> GoatRoute.PullRequests
            GoatRouteName.PullRequest -> {
                val number = p["number"]?.toIntOrNull() ?: return null
                GoatRoute.PullRequest(
                    environmentId = p["environmentId"] ?: return null,
                    projectId = p["projectId"] ?: return null,
                    repository = p["repository"] ?: return null,
                    number = number,
                )
            }
            // RN passes the link's query as the route params (BotsTabScreen.tsx:500-509 names them).
            GoatRouteName.GoatBot -> GoatRoute.GoatBot(
                botId = p["botId"] ?: query["botId"] ?: query["bot_id"],
                rosterEnvironmentId = p["rosterEnvironmentId"]
                    ?: query["rosterEnvironmentId"]
                    ?: query["environmentId"]
                    ?: query["environment_id"]
                    ?: query["machineId"]
                    ?: query["machine_id"]
                    ?: query["nodeId"]
                    ?: query["node_id"],
            )
            // `new/draft` links are rebuilt by GoatDeepLink before matching.
            GoatRouteName.Thread -> ref()?.let { GoatRoute.Thread(GoatThreadTarget.Existing(it), prompt = threadLinkPrompt(query["prompt"])) }
            // The link's other params (prompt, repo, pr, provider, model, ...) ride along (NewTaskRouteScreen.tsx:56-70).
            GoatRouteName.NewTaskProject -> GoatRoute.NewTaskProject(query["defaultMachine"] == "1", GoatRouteParams(query - "defaultMachine"))
            GoatRouteName.NewTaskEnvironment -> GoatRoute.NewTaskEnvironment
            GoatRouteName.NewTaskBranch -> GoatRoute.NewTaskBranch
            GoatRouteName.AddProject -> GoatRoute.AddProject(bag)
            GoatRouteName.AddProjectRepository -> GoatRoute.AddProjectRepository(bag)
            GoatRouteName.AddProjectDestination -> GoatRoute.AddProjectDestination(bag)
            GoatRouteName.AddProjectLocal -> GoatRoute.AddProjectLocal(bag)
            GoatRouteName.AddProjectNew -> GoatRoute.AddProjectNew(bag)
            GoatRouteName.NewTaskFiles -> GoatRoute.NewTaskFiles
            GoatRouteName.NewTaskFile -> p["path"]?.let { GoatRoute.NewTaskFile(it) }
            GoatRouteName.NewTaskAttachment -> p["attachmentId"]?.let {
                GoatRoute.NewTaskAttachment(it, query["name"], query["mimeType"], attachmentSizeParam(query["sizeBytes"]))
            }
            GoatRouteName.NewTaskThreadSettings -> GoatRoute.NewTaskThreadSettings
            GoatRouteName.ThreadTerminal -> ref()?.let { GoatRoute.ThreadTerminal(it) }
            // Hook for Wave 11F (N5-203/N5-205): parse deviceKey (RN DevicePreviewRouteScreen.tsx:61-83).
            GoatRouteName.ThreadDevicePreview -> ref()?.let {
                GoatRoute.ThreadDevicePreview(it, deviceKey = query["deviceKey"]?.ifEmpty { null })
            }
            // Hook for Wave 11F (N5-203/N5-205): parse tabId and surface (RN BrowserPreviewRouteScreen.tsx:71-108).
            GoatRouteName.ThreadBrowserPreview -> ref()?.let {
                GoatRoute.ThreadBrowserPreview(
                    ref = it,
                    tabId = query["tabId"]?.ifEmpty { null },
                    surface = if (query["surface"] == "desktop") RemoteBrowserSurface.DESKTOP else RemoteBrowserSurface.BROWSER,
                )
            }
            GoatRouteName.ThreadReview -> ref()?.let { GoatRoute.ThreadReview(it, turnRunId = query["turnRunId"]?.trim()?.ifEmpty { null }) }
            GoatRouteName.ThreadReviewComment -> ref()?.let { GoatRoute.ThreadReviewComment(it) }
            GoatRouteName.ProjectFiles -> {
                val environmentId = p["environmentId"] ?: return null
                GoatRoute.ProjectFiles(environmentId, p["projectId"] ?: return null)
            }
            GoatRouteName.ThreadFiles -> scope()?.let { GoatRoute.ThreadFiles(it) }
            GoatRouteName.ThreadFile -> {
                val scope = scope() ?: return null
                val path = p["path"]?.split("/")?.filter { it.isNotEmpty() } ?: return null
                GoatRoute.ThreadFile(scope, path, query["line"]?.toIntOrNull())
            }
            GoatRouteName.ThreadMcpApp -> {
                val ref = ref() ?: return null
                GoatRoute.ThreadMcpApp(
                    ref = ref,
                    itemId = p["itemId"] ?: return null,
                    conversationThreadId = query["conversationThreadId"],
                    revision = query["revision"],
                )
            }
            GoatRouteName.ThreadAttachment -> {
                val ref = ref() ?: return null
                GoatRoute.ThreadAttachment(
                    ref = ref,
                    attachmentId = p["attachmentId"] ?: return null,
                    fileName = query["name"],
                    mimeType = query["mimeType"],
                    sizeBytes = attachmentSizeParam(query["sizeBytes"]),
                )
            }
            GoatRouteName.GitOverview -> ref()?.let { GoatRoute.GitOverview(it) }
            GoatRouteName.ThreadPullRequests -> ref()?.let { GoatRoute.ThreadPullRequests(it) }
            GoatRouteName.GitCommit -> ref()?.let { GoatRoute.GitCommit(it) }
            GoatRouteName.GitBranches -> ref()?.let { GoatRoute.GitBranches(it) }
            GoatRouteName.GitConfirm -> ref()?.let { GoatRoute.GitConfirm(it, query["confirmAction"]) }
            GoatRouteName.Settings -> GoatRoute.Settings
            GoatRouteName.SettingsEnvironmentDetail -> p["environmentId"]?.let { GoatRoute.SettingsEnvironmentDetail(it) }
            GoatRouteName.SettingsOpenSourceLicense -> p["entryKey"]?.let { GoatRoute.SettingsOpenSourceLicense(it) }
            GoatRouteName.SettingsLegal -> GoatRoute.SettingsLegal
            GoatRouteName.Connections -> GoatRoute.Connections
            GoatRouteName.ConnectionsNew -> GoatRoute.ConnectionsNew(bag)
            GoatRouteName.Pair -> GoatRoute.Pair(bag)
            else -> GoatRoute.settingsPageRoute(match.name, bag)
        }
    }

    /** `decodeURIComponent` for a path segment: percent escapes only, a `+` stays a plus. */
    fun decodePathSegment(segment: String): String =
        runCatching { URLDecoder.decode(segment.replace("+", "%2B"), Charsets.UTF_8.name()) }.getOrDefault(segment)

    /** RN's string `sizeBytes` param (AttachmentFileScreen.tsx:63): a whole number of bytes, else none. */
    private fun attachmentSizeParam(raw: String?): Long? = raw?.toLongOrNull()?.takeIf { it >= 0 }
}
