package si.goat.mobile.navigation

import java.net.URLDecoder
import java.net.URLEncoder
import java.util.concurrent.atomic.AtomicInteger
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.ffi.DirectWave19BinaryWsAndPushUniFfi
import si.goat.mobile.core.ffi.RustCanonicalPushRoute
import si.goat.mobile.core.ffi.RustNormalizedPushNotification
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.push.RustPushPlatform

/** What an app link opens, resolved the way RN's linking config does (App.tsx:231-257, lib/appLinking.ts). */
sealed interface GoatDeepLink {
    data class Tab(val tab: WorkspaceTab) : GoatDeepLink
    data object SettingsTab : GoatDeepLink
    data class SettingsPage(val page: GoatRoute) : GoatDeepLink
    data class Detail(val route: GoatRoute) : GoatDeepLink
    data class Draft(val draft: GoatThreadDraft, val then: GoatRoute?) : GoatDeepLink
    data class Route(val route: GoatRoute) : GoatDeepLink {
        /** The request a Decisions link asks for. It is not part of equality: the link opens the same page without it. */
        var decisionTarget: GoatDecisionTarget? = null
            internal set
    }

    /** Canonical push metadata + deep-link resolved via Rust `normalize_push_payload_map` (`R-19D`). */
    data class ResolvedPushNotification(
        val isSilentDismiss: Boolean,
        val deepLinkUrl: String?,
        val alertKind: String,
        val environmentId: String?,
        val threadId: String?,
        val eventId: String?,
        val botId: String?,
        val requestId: String?,
        val artifactId: String?,
        val projectId: String?,
        val repository: String?,
        val prNumber: String?,
        val version: String?,
        val machineLabel: String?,
        val explicitUrl: String?,
        val preview: String?,
    )

    companion object {
        val schemes: Set<String> = setOf("goat2", "goat2-dev", "goat2-preview", BuildConfig.APP_SCHEME)
        /** Allowlisted HTTPS App Link hosts matching `crates/goat2-client-core/src/links/parser.rs`. */
        val allowedHttpsHosts: Set<String> = setOf("goat.si", "app.goat.si", "trygoat.ai", "app.trygoat.ai")
        val appScheme: String get() = BuildConfig.APP_SCHEME
        internal val PAIRING_ROUTES = setOf(GoatRouteName.Pair, GoatRouteName.ConnectionsNew, GoatRouteName.SettingsEnvironmentNew)
        private val PAIRING_TARGET_KEYS = setOf("routeFor", "preferRoute", "intent", "replaceEnvironmentId")
        private const val MAX_HTTPS_APP_LINK_LENGTH: Int = 2048

        /** Cold-start deep-link buffer backed by Rust `DeepLinkRouterHandle`. */
        val coldStartRouter: RustDeepLinkRouter = RustDeepLinkRouterBridge.createRouter(maxEntries = 16)

        @Volatile
        internal var directPushNormalizer: (RustPushPlatform?, Map<String, String>) -> RustNormalizedPushNotification? =
            DirectWave19BinaryWsAndPushUniFfi::normalizePushPayloadMap

        @Volatile
        internal var directPushAvailableProbe: () -> Boolean = {
            DirectWave19BinaryWsAndPushUniFfi.penIsDeviceStreamRoute("/ws/device-stream") != null
        }

        internal fun resetPushNormalizerForTests() {
            directPushNormalizer = DirectWave19BinaryWsAndPushUniFfi::normalizePushPayloadMap
            directPushAvailableProbe = { DirectWave19BinaryWsAndPushUniFfi.penIsDeviceStreamRoute("/ws/device-stream") != null }
        }

        fun parse(url: String): GoatDeepLink? {
            val colon = url.indexOf(':')
            if (colon <= 0 || url.substring(0, colon).lowercase() !in schemes) return null
            val rest = url.substring(colon + 1).substringBefore('#')
            return parse(rest.substringBefore('?'), parseQuery(rest.substringAfter('?', "")))
        }

        /**
         * Parses an incoming OS link across both custom GOAT schemes and allowlisted `https://`
         * App Links (`U-P0-11`), failing closed on untrusted hosts, ports, userinfo, traversal,
         * control characters, or blocked routes.
         */
        fun parseAppLink(url: String): GoatDeepLink? =
            parse(url) ?: parseHttpsAppLink(url)

        /** Parses an allowlisted `https://` App Link (`goat.si`, `app.goat.si`, `trygoat.ai`, `app.trygoat.ai`). */
        fun parseHttpsAppLink(url: String): GoatDeepLink? =
            normalizeHttpsAppLink(url)?.let(::parse)

        /**
         * Validates an `https://` App Link against [allowedHttpsHosts] and strict fail-closed
         * URI security checks, normalizing it to `${appScheme}://<path>[?<query>]` for routing.
         * Returns `null` for non-HTTPS schemes, untrusted hosts, custom ports, userinfo, unsafe
         * percent escapes, path traversal, blocked routes, or unroutable web paths.
         */
        fun normalizeHttpsAppLink(rawUrl: String): String? {
            if (rawUrl.isEmpty() || rawUrl.length > MAX_HTTPS_APP_LINK_LENGTH) return null
            if (rawUrl.any { it.isISOControl() || it == '\\' }) return null
            val trimmed = rawUrl.trim()
            if (trimmed.isEmpty() || !trimmed.startsWith("https://", ignoreCase = true)) return null
            val lower = trimmed.lowercase()
            if (hasEncodedControlOrBackslash(lower)) return null
            val afterScheme = trimmed.substring("https://".length)
            if (afterScheme.isEmpty() || afterScheme.startsWith("/")) return null
            val beforeFragment = afterScheme.substringBefore('#')
            val authorityAndPath = beforeFragment.substringBefore('?')
            val lowerAuthorityAndPath = authorityAndPath.lowercase()
            if (hasUnsafePercentEscape(lowerAuthorityAndPath) || (lowerAuthorityAndPath.contains("%2f") && !hasSlashOnlyInRepository(lowerAuthorityAndPath))) return null
            if (authorityAndPath.contains('@')) return null
            val rawAuthority = authorityAndPath.substringBefore('/')
            if (rawAuthority.isEmpty() || rawAuthority.contains(':') || rawAuthority.any(Char::isWhitespace)) return null
            val host = rawAuthority.lowercase()
            if (host !in allowedHttpsHosts) return null
            val rawPath = authorityAndPath.substringAfter('/', "")
            if (rawPath.isEmpty()) return null
            val normalizedPath = rawPath.trim('/')
            if (normalizedPath.isEmpty() || isBlockedNotificationPath(normalizedPath)) return null
            for ((index, rawSegment) in normalizedPath.split('/').withIndex()) {
                if (rawSegment.isEmpty() || rawSegment == "." || rawSegment == "..") return null
                val decoded = GoatLinkMatcher.decodePathSegment(rawSegment)
                if (index == REPOSITORY_SEGMENT && '/' in decoded && REPOSITORY.matches(decoded)) continue
                if (decoded.isEmpty() || decoded == "." || decoded == ".." ||
                    decoded.any { it.isISOControl() || it == '/' || it == '\\' }
                ) {
                    return null
                }
            }
            val parsedUri = runCatching { java.net.URI(trimmed) }.getOrNull() ?: return null
            if (!"https".equals(parsedUri.scheme, ignoreCase = true)) return null
            if (parsedUri.host?.lowercase() != host) return null
            if (parsedUri.port != -1 || !parsedUri.rawUserInfo.isNullOrEmpty()) return null
            val rawQuery = beforeFragment.substringAfter('?', "")
            if (rawQuery.isNotEmpty()) {
                val parsedQuery = parseQuery(rawQuery)
                if (parsedQuery.entries.any { (k, v) -> k.any(Char::isISOControl) || v.any(Char::isISOControl) }) {
                    return null
                }
            }
            val candidate = buildString {
                append(appScheme)
                append("://")
                append(normalizedPath)
                if (rawQuery.isNotEmpty()) {
                    append('?')
                    append(rawQuery)
                }
            }
            return candidate.takeIf { parse(it) != null }
        }

        /** Rejects encoded ASCII controls (`%00`-`%1f`, `%7f`), UTF-8 C1 controls (`%c2%80`-`%c2%9f`), and `%5c`. */
        private fun hasEncodedControlOrBackslash(lower: String): Boolean {
            if (lower.contains("%5c") || lower.contains("%7f")) return true
            var i = lower.indexOf('%')
            while (i >= 0 && i + 2 < lower.length) {
                val hi = Character.digit(lower[i + 1], 16)
                val lo = Character.digit(lower[i + 2], 16)
                if (hi >= 0 && lo >= 0) {
                    val byteVal = (hi shl 4) or lo
                    if (byteVal < 0x20 || byteVal == 0x7F) return true
                    if (byteVal == 0xC2 && i + 5 < lower.length && lower[i + 3] == '%') {
                        val b2Hi = Character.digit(lower[i + 4], 16)
                        val b2Lo = Character.digit(lower[i + 5], 16)
                        if (b2Hi >= 0 && b2Lo >= 0 && (((b2Hi shl 4) or b2Lo) in 0x80..0x9F)) return true
                    }
                }
                i = lower.indexOf('%', i + 1)
            }
            return false
        }

        fun parse(rawPath: String, query: Map<String, String> = emptyMap()): GoatDeepLink? {
            val path = rawPath.trim('/')
            if (path.isEmpty() || RustDeepLinkRouterBridge.isBlockedPath(path)) return null
            val segments = path.split("/")
            if (segments.size == 1) WorkspaceTab.entries.firstOrNull { it.route == segments[0].lowercase() }?.let { return Tab(it) }
            if (segments[0].lowercase() == "threads" && segments.size >= 2 && (segments.size == 2 || segments[1].isEmpty() || segments[2].isEmpty())) {
                return Tab(WorkspaceTab.THREADS)
            }
            if (segments.size >= 2 && segments[0] == "new" && segments[1] == "draft") return draftLink(segments, query)
            val match = GoatLinkMatcher.match(segments) ?: return null
            val route = withoutPairingTarget(GoatLinkMatcher.route(match, query) ?: return null)
            return when {
                route.name == GoatRouteName.Settings -> SettingsTab
                route.name in GoatNavigator.WORKSPACE_PAGES -> Detail(route)
                route.name.isSettingsPage -> SettingsPage(route)
                route.name == GoatRouteName.Decisions -> Route(route).apply { decisionTarget = GoatDecisionTarget.from(query) }
                else -> Route(route)
            }
        }

        private fun draftLink(segments: List<String>, query: Map<String, String>): GoatDeepLink? {
            val typed = setOf("branch", "worktreePath", "environmentId", "projectId", "requestId", "defaultMachine")
            val draft = GoatThreadDraft(
                requestId = query["requestId"] ?: java.util.UUID.randomUUID().toString(),
                environmentId = query["environmentId"],
                projectId = query["projectId"],
                defaultMachine = query["defaultMachine"] == "1",
                extras = query.filterKeys { it !in typed },
            )
            if (segments.size <= 2) return Draft(draft, then = null)
            val match = GoatLinkMatcher.match(segments) ?: return null
            if (match.name == GoatRouteName.Thread) return null
            return Draft(draft, then = GoatLinkMatcher.route(match, query) ?: return null)
        }

        internal fun withoutPairingTarget(route: GoatRoute): GoatRoute {
            if (route.name !in PAIRING_ROUTES) return route
            val params = route.pairingParams().values.filterKeys { it !in PAIRING_TARGET_KEYS } + ("intent" to "add-server")
            return route.withPairingParams(GoatRouteParams(params))
        }

        private fun parseQuery(query: String): Map<String, String> {
            if (query.isEmpty()) return emptyMap()
            val result = LinkedHashMap<String, String>()
            for (pair in query.split('&')) {
                if (pair.isEmpty()) continue
                val key = decodeQuery(pair.substringBefore('='))
                if (key !in result) result[key] = decodeQuery(pair.substringAfter('=', ""))
            }
            return result
        }

        private fun decodeQuery(value: String): String = runCatching { URLDecoder.decode(value, Charsets.UTF_8.name()) }.getOrDefault(value)
        private fun encodeUriPart(value: String): String = URLEncoder.encode(value, Charsets.UTF_8.name()).replace("+", "%20")

        private val DISMISS_KINDS = setOf("dismiss", "notification_dismissed", "silent_dismiss")
        private val DISMISS_REASONS = setOf("request_resolved", "thread_read")
        private val EXPLICIT_URL_KEYS = listOf("url", "deepLink", "deep_link", "link")
        private val ENV_KEYS = listOf("environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id")
        private val THREAD_KEYS = listOf("threadId", "thread_id", "taskId", "task_id")
        private val EVENT_KEYS = listOf("eventId", "event_id", "google.message_id")
        private val BOT_KEYS = listOf("botId", "bot_id")
        private val REQUEST_KEYS = listOf("requestId", "request_id", "decisionId", "decision_id", "handoffId", "handoff_id")
        private val ARTIFACT_KEYS = listOf("artifactId", "artifact_id")
        private val PROJECT_KEYS = listOf("projectId", "project_id")
        private val REPO_KEYS = listOf("repository", "repo")
        private val PR_NUM_KEYS = listOf("prNumber", "pr_number", "pullRequestNumber", "number")
        private val VERSION_KEYS = listOf("version", "artifactVersion")
        private val LABEL_KEYS = listOf("machineLabel", "machine_label", "environmentName")

        internal fun flattenNotificationPayload(raw: Map<String, String>): Map<String, String> {
            val out = LinkedHashMap<String, String>()
            for (container in listOf("data", "goat")) {
                val nested = raw[container]?.trim() ?: continue
                if (nested.startsWith("{") && nested.endsWith("}")) {
                    runCatching { JSONObject(nested) }.getOrNull()?.let { o ->
                        o.keys().forEach { k -> if (!o.isNull(k)) o.opt(k)?.toString()?.trim()?.takeIf(String::isNotEmpty)?.let { out[k] = it } }
                    }
                }
            }
            for ((k, v) in raw) v.trim().takeIf(String::isNotEmpty)?.let { out[k] = it }
            return out
        }

        private fun validOpaqueId(raw: String?): String? = raw?.trim()?.takeIf { s ->
            s.isNotEmpty() && s.length <= 256 && s != "." && s != ".." && !s.contains("..") && s.none { it.isWhitespace() || it.isISOControl() || it == '\\' }
        }

        private fun firstId(p: Map<String, String>, keys: List<String>): String? = keys.firstNotNullOfOrNull { validOpaqueId(p[it]) }
        private fun firstPosInt(p: Map<String, String>, keys: List<String>): Int? = keys.firstNotNullOfOrNull { p[it]?.trim()?.toIntOrNull()?.takeIf { n -> n > 0 } }
        private fun firstCleanText(p: Map<String, String>, keys: List<String>, maxLen: Int = 256): String? =
            keys.firstNotNullOfOrNull { k -> p[k]?.trim()?.takeIf { it.isNotEmpty() && it.length <= maxLen && !it.contains("..") && it.none(Char::isISOControl) } }

        private fun buildQuery(params: List<Pair<String, String?>>): String {
            val pairs = params.mapNotNull { (k, v) -> v?.trim()?.takeIf(String::isNotEmpty)?.let { "${encodeUriPart(k)}=${encodeUriPart(it)}" } }
            return if (pairs.isEmpty()) "" else "?" + pairs.joinToString("&")
        }

        private fun isBlockedNotificationPath(rawPath: String): Boolean {
            val t = rawPath.trim('/').lowercase()
            if (t.isEmpty() || RustDeepLinkRouterBridge.isBlockedPath(t)) return true
            val idx = t.indexOf("/--/")
            return idx >= 0 && t.substring(idx + 4).let { it.isEmpty() || RustDeepLinkRouterBridge.isBlockedPath(it) }
        }

        internal fun validateNotificationExplicitUrl(rawUrl: String): String? {
            val t = rawUrl.trim()
            val low = t.lowercase()
            if (t.isEmpty() || t.length > 2048 || t.any { it.isISOControl() || it == '\\' } || hasUnsafePercentEscape(low)) return null
            val candidate = when {
                t.startsWith("/") -> {
                    val p = t.substringBefore('#').substringBefore('?')
                    if (t.startsWith("//") || p.contains('@') || isBlockedNotificationPath(p)) return null
                    "${appScheme}://${t.removePrefix("/")}"
                }
                t.startsWith("https://", ignoreCase = true) -> {
                    return normalizeHttpsAppLink(t)
                }
                t.contains("://") -> {
                    val scheme = t.substringBefore("://").lowercase()
                    val body = t.substringAfter("://").substringBefore('#').substringBefore('?')
                    if (scheme !in schemes || body.isEmpty() || body.contains('@') || isBlockedNotificationPath(body)) return null
                    t
                }
                else -> return null
            }
            val parsedUri = runCatching { java.net.URI(candidate) }.getOrNull() ?: return null
            if (parsedUri.port != -1 || !parsedUri.rawUserInfo.isNullOrEmpty()) return null
            return candidate.takeIf { parse(it) != null }
        }

        private const val REPOSITORY_SEGMENT = 3
        private val REPOSITORY = Regex("""^[\w-][\w.-]*(?:/[\w-][\w.-]*)+$""")

        /** A repository is `owner/name`, so the link of a pull request has to carry its slash encoded. No other link may. */
        private fun hasSlashOnlyInRepository(lowerAuthorityAndPath: String): Boolean {
            val segments = lowerAuthorityAndPath.substringAfter('/', "").trim('/').split('/')
            return segments.size == 5 && segments[0] == "pull-requests" &&
                segments.withIndex().none { (index, segment) -> index != REPOSITORY_SEGMENT && "%2f" in segment } && "%2f" !in lowerAuthorityAndPath.substringBefore('/')
        }

        private fun hasUnsafePercentEscape(lower: String): Boolean {
            if (lower.contains("%2e") || lower.contains("%5c") || lower.contains("%25") || lower.contains("%7f")) return true
            var i = lower.indexOf('%')
            while (i >= 0 && i + 2 < lower.length) {
                val hi = Character.digit(lower[i + 1], 16)
                val lo = Character.digit(lower[i + 2], 16)
                if (hi >= 0 && lo >= 0 && ((hi shl 4) or lo) < 0x20) return true
                i = lower.indexOf('%', i + 1)
            }
            return false
        }

        private fun isForeignNativeFlavorScheme(rawUrl: String): Boolean {
            val scheme = rawUrl.trim().substringBefore("://", "").lowercase()
            return (scheme == "goat2-native" || scheme == "goat2-native-dev") && scheme != appScheme.lowercase()
        }

        fun isSilentNotificationDismiss(data: Map<String, String>): Boolean {
            directPushNormalizer(RustPushPlatform.FCM, data)?.let { return it.route is RustCanonicalPushRoute.SilentDismiss }
            if (directPushAvailableProbe()) return false
            val p = flattenNotificationPayload(data)
            return (p["type"] ?: p["kind"]).orEmpty().trim().lowercase() in DISMISS_KINDS || p["reason"].orEmpty().trim().lowercase() in DISMISS_REASONS
        }

        private fun alertKindFor(rawKind: String?): String = when (rawKind?.trim()?.lowercase().orEmpty()) {
            "bot_reply", "goat-bot-attention", "bot" -> "bot_reply"
            "needs_you", "decision", "handoff" -> rawKind!!.trim().lowercase()
            "pr", "pull_request", "pull-request" -> "pr"
            "artifact" -> "artifact"
            "turn_completed", "turn_failed" -> rawKind!!.trim().lowercase()
            else -> "needs_you"
        }

        private fun threadDeepLink(env: String?, rawThread: String?, reqId: String?): String? {
            if (env == null || rawThread == null) return null
            val unwrapped = RustWave2WireAndFindAdapter.unwrapThreadId(rawThread, env).takeIf { validOpaqueId(it) != null } ?: return null
            return "${appScheme}://threads/${encodeUriPart(env)}/${encodeUriPart(unwrapped)}${buildQuery(listOf("requestId" to reqId))}"
        }

        /**
         * The thread of a bot alert when it names one: a bot has several chats, and [GoatNavigator] opens the one with that
         * thread. The bot alone would open its main chat.
         */
        private fun botDeepLink(env: String?, thread: String?, reqId: String?, bot: String?): String =
            threadDeepLink(env, thread, reqId)
                ?: if (bot != null) "${appScheme}://bot${buildQuery(listOf("botId" to bot, "rosterEnvironmentId" to env))}" else "${appScheme}://bot"

        /**
         * Resolves a push payload via canonical Rust `normalize_push_payload_map` (`R-19D`),
         * failing closed on invalid/blocked payloads when native Rust `.so` is loaded.
         */
        internal fun resolvePushNotification(data: Map<String, String>): ResolvedPushNotification? {
            val flat = flattenNotificationPayload(data)
            val rawExplicitUrl = EXPLICIT_URL_KEYS.firstNotNullOfOrNull { flat[it]?.trim()?.takeIf(String::isNotEmpty) }
            val projectId = firstId(flat, PROJECT_KEYS)
            val version = firstPosInt(flat, VERSION_KEYS)?.toString()
            val machineLabel = firstCleanText(flat, LABEL_KEYS, maxLen = 128)
            val preview = flat["preview"]?.trim()?.takeIf(String::isNotEmpty)

            fun makeResolved(
                dismiss: Boolean, url: String?, kind: String?, env: String?, thread: String?,
                event: String?, bot: String?, req: String?, art: String?, repo: String?, prNum: String?,
            ) = ResolvedPushNotification(dismiss, url, alertKindFor(kind), env, thread, event, bot, req, art, projectId, repo, prNum, version, machineLabel, rawExplicitUrl, preview)

            directPushNormalizer(RustPushPlatform.FCM, data)?.let { norm ->
                val topEnv = norm.environmentId ?: norm.machineId
                if (norm.route is RustCanonicalPushRoute.SilentDismiss) {
                    return makeResolved(true, null, norm.kind, topEnv, norm.threadId, norm.eventId, norm.botId, norm.requestId, null, null, null)
                }
                if (norm.route is RustCanonicalPushRoute.Ignore) return null
                if (rawExplicitUrl != null && isForeignNativeFlavorScheme(rawExplicitUrl)) return null
                val rendered = renderCanonicalRoute(norm, projectId, version, machineLabel)
                val safeUrl = rendered.url?.takeIf { parse(it) != null } ?: return null
                return makeResolved(
                    false, safeUrl, norm.kind, rendered.envId ?: topEnv, rendered.threadId,
                    norm.eventId ?: firstId(flat, EVENT_KEYS), rendered.botId, rendered.reqId,
                    rendered.artifactId, rendered.repo, rendered.prNum,
                )
            }

            // Fail closed unconditionally when native Rust .so rejected the push payload.
            if (directPushAvailableProbe()) return null

            return resolvePushFallbackJvm(flat, rawExplicitUrl, projectId, version, machineLabel, preview)
        }

        private data class RenderedRoute(val url: String?, val envId: String?, val artifactId: String?, val repo: String?, val prNum: String?, val reqId: String?, val botId: String?, val threadId: String?)

        private fun renderCanonicalRoute(norm: RustNormalizedPushNotification, projectId: String?, version: String?, machineLabel: String?): RenderedRoute {
            val env = norm.environmentId ?: norm.machineId
            val kind = norm.kind?.trim()?.lowercase().orEmpty()
            return when (val r = norm.route) {
                is RustCanonicalPushRoute.Thread -> {
                    val tEnv = r.environmentId ?: r.machineId ?: env
                    RenderedRoute(threadDeepLink(tEnv, r.threadId, norm.requestId) ?: "${appScheme}://threads", tEnv, null, null, null, norm.requestId, norm.botId, r.threadId)
                }
                is RustCanonicalPushRoute.Bot -> {
                    val bEnv = r.environmentId ?: r.machineId ?: env
                    val u = botDeepLink(bEnv, r.threadId ?: norm.threadId, norm.requestId, r.botId)
                    RenderedRoute(u, bEnv, null, null, null, norm.requestId, r.botId ?: norm.botId, r.threadId ?: norm.threadId)
                }
                is RustCanonicalPushRoute.Decision -> {
                    val dEnv = r.environmentId ?: r.machineId ?: env
                    val req = r.requestId ?: r.decisionId ?: norm.requestId
                    val u = threadDeepLink(dEnv, r.threadId ?: norm.threadId, req)
                        ?: "${appScheme}://decisions${buildQuery(listOf("requestId" to req, "environmentId" to dEnv, "threadId" to (r.threadId ?: norm.threadId), "kind" to if (kind == "decision") "decision" else null))}"
                    RenderedRoute(u, dEnv, null, null, null, req, norm.botId, r.threadId ?: norm.threadId)
                }
                is RustCanonicalPushRoute.Handoff -> {
                    val hEnv = r.environmentId ?: r.machineId ?: env
                    val req = r.handoffId ?: norm.requestId
                    val u = threadDeepLink(hEnv, r.threadId ?: norm.threadId, req)
                        ?: "${appScheme}://decisions${buildQuery(listOf("requestId" to req, "environmentId" to hEnv, "threadId" to (r.threadId ?: norm.threadId), "kind" to "handoff"))}"
                    RenderedRoute(u, hEnv, null, null, null, req, norm.botId, r.threadId ?: norm.threadId)
                }
                is RustCanonicalPushRoute.PullRequest -> {
                    val pEnv = r.environmentId ?: r.machineId ?: env
                    val prNumStr = r.number?.toString()
                    val prThread = (r.threadId ?: norm.threadId)?.let { tid ->
                        if (pEnv != null) RustWave2WireAndFindAdapter.unwrapThreadId(tid, pEnv).takeIf { validOpaqueId(it) != null } else null
                    }
                    val u = when {
                        pEnv != null && projectId != null && r.repository != null && r.number != null ->
                            "${appScheme}://pull-requests/${encodeUriPart(pEnv)}/${encodeUriPart(projectId)}/${encodeUriPart(r.repository)}/${r.number}"
                        pEnv != null && prThread != null ->
                            "${appScheme}://threads/${encodeUriPart(pEnv)}/${encodeUriPart(prThread)}/pull-requests"
                        else -> "${appScheme}://pull-requests"
                    }
                    RenderedRoute(u, pEnv, null, r.repository, prNumStr, norm.requestId, norm.botId, r.threadId ?: norm.threadId)
                }
                is RustCanonicalPushRoute.Artifact -> {
                    val aEnv = r.environmentId ?: r.machineId ?: env
                    val u = if (aEnv != null) "${appScheme}://artifacts/${encodeUriPart(aEnv)}/${encodeUriPart(r.artifactId)}${buildQuery(listOf("version" to version, "machineLabel" to machineLabel))}"
                    else threadDeepLink(aEnv, r.threadId ?: norm.threadId, norm.requestId) ?: "${appScheme}://library"
                    RenderedRoute(u, aEnv, r.artifactId, null, null, norm.requestId, norm.botId, r.threadId ?: norm.threadId)
                }
                is RustCanonicalPushRoute.Inbox -> {
                    val iEnv = r.environmentId ?: r.machineId ?: env
                    val u = when { r.filter == "artifacts" -> "${appScheme}://library"; kind in setOf("turn_completed", "turn_failed") -> "${appScheme}://threads"; else -> "${appScheme}://inbox" }
                    RenderedRoute(u, iEnv, null, null, null, norm.requestId, norm.botId, norm.threadId)
                }
                is RustCanonicalPushRoute.Pairing -> RenderedRoute("${appScheme}://pair${buildQuery(listOf("code" to r.inviteCode))}", env, null, null, null, norm.requestId, norm.botId, norm.threadId)
                is RustCanonicalPushRoute.Settings -> {
                    val sec = r.section?.trim()?.takeIf { it.isNotEmpty() }
                    val u = when {
                        sec == null -> "${appScheme}://settings"
                        sec.lowercase() in setOf("auth", "waitlist") -> null
                        else -> "${appScheme}://settings/${encodeUriPart(sec)}"
                    }
                    RenderedRoute(u, env, null, null, null, norm.requestId, norm.botId, norm.threadId)
                }
                is RustCanonicalPushRoute.SilentDismiss, is RustCanonicalPushRoute.Ignore -> RenderedRoute(null, null, null, null, null, null, null, null)
            }
        }

        private fun resolvePushFallbackJvm(
            p: Map<String, String>, rawUrl: String?, projectId: String?, version: String?, machineLabel: String?, preview: String?,
        ): ResolvedPushNotification? {
            val dismiss = (p["type"] ?: p["kind"]).orEmpty().trim().lowercase() in DISMISS_KINDS || p["reason"].orEmpty().trim().lowercase() in DISMISS_REASONS
            val rawEnv = firstId(p, ENV_KEYS); val rawThr = firstId(p, THREAD_KEYS)
            val scoped = rawThr?.let { HostScopedThreadId.parse(it, rawEnv.orEmpty()) }
            val env = rawEnv ?: scoped?.environmentId?.takeIf(String::isNotEmpty)
            val thr = rawThr?.let { if (env != null) RustWave2WireAndFindAdapter.unwrapThreadId(it, env) else scoped?.threadId?.takeIf(String::isNotEmpty) ?: it }?.takeIf { validOpaqueId(it) != null }
            val bot = firstId(p, BOT_KEYS); val req = firstId(p, REQUEST_KEYS); val art = firstId(p, ARTIFACT_KEYS)
            val repo = firstCleanText(p, REPO_KEYS); val prNum = firstPosInt(p, PR_NUM_KEYS); val evId = firstId(p, EVENT_KEYS)
            val kind = p["kind"].orEmpty().trim().lowercase()
            if (dismiss) return ResolvedPushNotification(true, null, alertKindFor(kind), env, thr, evId, bot, req, art, projectId, repo, prNum?.toString(), version, machineLabel, rawUrl, preview)
            if (kind == "settings_test") return null
            val url = if (rawUrl != null) validateNotificationExplicitUrl(rawUrl) else when (kind) {
                "artifact" -> if (env != null && art != null) "${appScheme}://artifacts/${encodeUriPart(env)}/${encodeUriPart(art)}${buildQuery(listOf("version" to version, "machineLabel" to machineLabel))}" else threadDeepLink(env, thr, req) ?: "${appScheme}://library"
                "pr", "pull_request", "pull-request" -> when {
                    env != null && projectId != null && repo != null && prNum != null -> "${appScheme}://pull-requests/${encodeUriPart(env)}/${encodeUriPart(projectId)}/${encodeUriPart(repo)}/$prNum"
                    env != null && thr != null -> "${appScheme}://threads/${encodeUriPart(env)}/${encodeUriPart(thr)}/pull-requests"
                    else -> "${appScheme}://pull-requests"
                }
                // A task id is no chat, so only a real thread id names one here, as in push_normalizer.rs.
                "bot_reply", "goat-bot-attention" -> botDeepLink(env, thr.takeIf { firstId(p, listOf("threadId", "thread_id")) != null }, req, bot)
                "decision", "handoff" -> threadDeepLink(env, thr, req) ?: "${appScheme}://decisions${buildQuery(listOf("requestId" to req, "environmentId" to env, "threadId" to thr, "kind" to kind))}"
                "needs_you" -> threadDeepLink(env, thr, req) ?: "${appScheme}://decisions${buildQuery(listOf("requestId" to req, "environmentId" to env, "threadId" to thr))}"
                "turn_completed", "turn_failed" -> threadDeepLink(env, thr, req) ?: "${appScheme}://threads"
                else -> when {
                    env != null && art != null && thr == null -> "${appScheme}://artifacts/${encodeUriPart(env)}/${encodeUriPart(art)}${buildQuery(listOf("version" to version, "machineLabel" to machineLabel))}"
                    threadDeepLink(env, thr, req) != null -> threadDeepLink(env, thr, req)
                    bot != null -> "${appScheme}://bot${buildQuery(listOf("botId" to bot, "rosterEnvironmentId" to env))}"
                    req != null -> "${appScheme}://decisions${buildQuery(listOf("requestId" to req, "environmentId" to env, "threadId" to thr))}"
                    else -> null
                }
            }
            return url?.let { ResolvedPushNotification(false, it, alertKindFor(kind), env, thr, evId, bot, req, art, projectId, repo, prNum?.toString(), version, machineLabel, rawUrl, preview) }
        }

        fun buildNotificationDeepLinkUrl(data: Map<String, String>): String? =
            resolvePushNotification(data)?.takeIf { !it.isSilentDismiss }?.deepLinkUrl

        fun fromNotificationData(data: Map<String, String>): GoatDeepLink? =
            buildNotificationDeepLinkUrl(data)?.let(::parse)
    }
}

private val pairingFormLinkDelivery = AtomicInteger(0)

internal fun GoatRoute.pairingParams(): GoatRouteParams = when (this) {
    is GoatRoute.Pair -> params; is GoatRoute.ConnectionsNew -> params; is GoatRoute.SettingsPage -> params; else -> GoatRouteParams.None
}

internal fun GoatRoute.withPairingParams(params: GoatRouteParams): GoatRoute = when (this) {
    is GoatRoute.Pair -> copy(params = params); is GoatRoute.ConnectionsNew -> copy(params = params); is GoatRoute.SettingsPage -> copy(params = params); else -> this
}

fun GoatNavigator.open(link: GoatDeepLink): Boolean {
    if (linkRoutes(link).any { !canDraw(it) }) return false
    pairingFormLinkTarget(link)?.let { linked ->
        val top = stack.last()
        val params = GoatRouteParams(linked.pairingParams().values + ("linkDelivery" to pairingFormLinkDelivery.incrementAndGet().toString()))
        state.setStack(stack.dropLast(1) + top.copy(route = top.route.withPairingParams(params)))
        return true
    }
    return when (link) {
        is GoatDeepLink.Tab -> { state.setStack(emptyList()); state.selectedTab = link.tab; true }
        GoatDeepLink.SettingsTab -> { state.setStack(listOf(stack.firstOrNull { it.route.name == GoatRouteName.Settings } ?: state.entry(GoatRoute.Settings))); true }
        is GoatDeepLink.SettingsPage -> if (canDraw(GoatRoute.Settings)) openSettings(link.page) else navigate(link.page)
        is GoatDeepLink.Detail -> selectDetail(link.route)
        is GoatDeepLink.Draft -> selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(link.draft))) && (link.then == null || navigate(link.then))
        is GoatDeepLink.Route -> navigate(link.decisionTarget?.let(::DecisionTargetRoute) ?: link.route)
    }
}

private fun linkRoutes(link: GoatDeepLink): List<GoatRoute> = when (link) {
    is GoatDeepLink.Tab -> emptyList(); GoatDeepLink.SettingsTab -> listOf(GoatRoute.Settings); is GoatDeepLink.SettingsPage -> listOf(link.page)
    is GoatDeepLink.Detail -> listOf(link.route); is GoatDeepLink.Draft -> listOfNotNull(GoatRoute.Thread(GoatThreadTarget.Draft(link.draft)), link.then); is GoatDeepLink.Route -> listOf(link.route)
}

fun GoatNavigator.open(url: String): Boolean {
    val known = urlWithMachines(url, machineOf)
    val link = GoatDeepLink.parseAppLink(known) ?: return false
    return open(link).also { if (it) rememberLink(known, link.singleRoute()) }
}

private fun GoatNavigator.pairingFormLinkTarget(link: GoatDeepLink): GoatRoute? {
    if (stack.lastOrNull()?.route?.name !in GoatDeepLink.PAIRING_ROUTES) return null
    val linked = when (link) { is GoatDeepLink.Route -> link.route; is GoatDeepLink.SettingsPage -> link.page; is GoatDeepLink.Draft -> link.then; else -> null }
    return linked?.takeIf { it.name in GoatDeepLink.PAIRING_ROUTES }
}
