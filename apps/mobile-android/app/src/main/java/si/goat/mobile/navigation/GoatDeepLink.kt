package si.goat.mobile.navigation

import java.net.URLDecoder
import java.net.URLEncoder
import java.util.concurrent.atomic.AtomicInteger
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.models.HostScopedThreadId

/**
 * What an app link opens, resolved the way RN's linking config does (App.tsx:231-257, lib/appLinking.ts).
 */
sealed interface GoatDeepLink {
    /** `goat2://bots|threads|inbox|library`: Home on that tab, nothing above it (appLinking.ts:82-119). */
    data class Tab(val tab: WorkspaceTab) : GoatDeepLink

    /** `goat2://settings`: the Settings list (settings-navigation.ts:98-110). */
    data object SettingsTab : GoatDeepLink

    /** `goat2://settings/<page>`: that page above the Settings list. */
    data class SettingsPage(val page: GoatRoute) : GoatDeepLink

    /** Thread, PullRequest and GoatBot links select the detail like its list row (workspace-detail-selection.ts:264-272). */
    data class Detail(val route: GoatRoute) : GoatDeepLink

    /** `new/draft[/<screen>]`: a Thread draft, then the linked draft screen above it (appLinking.ts:121-142). */
    data class Draft(val draft: GoatThreadDraft, val then: GoatRoute?) : GoatDeepLink

    /** Any other linked route opens on top with its presentation (React Navigation's navigate). */
    data class Route(val route: GoatRoute) : GoatDeepLink

    companion object {
        /**
         * RN's three schemes, which RN accepts on every build (APP_SCHEMES, packages/goat2-client/src/shared/
         * mobileAppIdentity.ts:44-49: "links may arrive on any of them"), plus this build's own scheme, the one its
         * manifest registers (BuildConfig.APP_SCHEME, set beside the appScheme placeholder in app/build.gradle.kts).
         * Another flavor's native scheme is not this app's and opens nothing.
         */
        val schemes: Set<String> = setOf("goat2", "goat2-dev", "goat2-preview", BuildConfig.APP_SCHEME)

        /**
         * The scheme this build writes into links it shows or shares (pairing helper text, prompt links): its own
         * manifest scheme, so the link opens this app.
         */
        val appScheme: String get() = BuildConfig.APP_SCHEME

        /** The routes the pairing form opens from (appLinking.ts:147-206). */
        internal val PAIRING_ROUTES = setOf(GoatRouteName.Pair, GoatRouteName.ConnectionsNew, GoatRouteName.SettingsEnvironmentNew)

        /** Params a link may not set on the pairing form (withoutPairingTarget, appLinking.ts:147-165). */
        private val PAIRING_TARGET_KEYS = setOf("routeFor", "preferRoute", "intent", "replaceEnvironmentId")

        /** Cold-start deep-link buffer backed by Rust `DeepLinkRouterHandle`. */
        val coldStartRouter: RustDeepLinkRouter = RustDeepLinkRouterBridge.createRouter(maxEntries = 16)

        /** Parses a link. Null for links RN does not route (`shouldHandleAppLink`) or that match no route. */
        fun parse(url: String): GoatDeepLink? {
            val colon = url.indexOf(':')
            if (colon <= 0) return null
            if (url.substring(0, colon).lowercase() !in schemes) return null
            val rest = url.substring(colon + 1).substringBefore('#')
            return parse(rest.substringBefore('?'), parseQuery(rest.substringAfter('?', "")))
        }

        /** Path form of [parse], without scheme: e.g. `threads/env-1/thread-9`. */
        fun parse(rawPath: String, query: Map<String, String> = emptyMap()): GoatDeepLink? {
            val path = rawPath.trim('/')
            // Screen empty/blocked/traversal paths via Rust DeepLinkRouterHandle policy.
            if (path.isEmpty() || RustDeepLinkRouterBridge.isBlockedPath(path)) return null
            val segments = path.split("/")
            if (segments.size == 1) {
                WorkspaceTab.entries.firstOrNull { it.route == segments[0].lowercase() }?.let { return Tab(it) }
            }
            // `threads/env-1` or `threads//thread-1` lands on Threads (isIncompleteThreadLinkPath, appLinking.ts:71-75).
            if (segments[0].lowercase() == "threads" && segments.size >= 2 &&
                (segments.size == 2 || segments[1].isEmpty() || segments[2].isEmpty())
            ) {
                return Tab(WorkspaceTab.THREADS)
            }
            if (segments.size >= 2 && segments[0] == "new" && segments[1] == "draft") return draftLink(segments, query)
            val match = GoatLinkMatcher.match(segments) ?: return null
            val route = withoutPairingTarget(GoatLinkMatcher.route(match, query) ?: return null)
            return when {
                route.name == GoatRouteName.Settings -> SettingsTab
                route.name in GoatNavigator.WORKSPACE_PAGES -> Detail(route)
                route.name.isSettingsPage -> SettingsPage(route)
                else -> Route(route)
            }
        }

        /** RN keeps the link's params as the draft, minus the checkout the draft screen takes from the draft. */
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

        /** Pairing links ask for a new machine whatever target they name (appLinking.ts:147-165). */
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
                // The first value wins, as React Navigation reads a repeated key as its first value.
                if (key !in result) result[key] = decodeQuery(pair.substringAfter('=', ""))
            }
            return result
        }

        private fun decodeQuery(value: String): String =
            runCatching { URLDecoder.decode(value, Charsets.UTF_8.name()) }.getOrDefault(value)

        private fun encodeUriPart(value: String): String =
            URLEncoder.encode(value, Charsets.UTF_8.name()).replace("+", "%20")

        private val SILENT_DISMISS_KINDS = setOf("dismiss", "notification_dismissed", "silent_dismiss")
        private val SILENT_DISMISS_REASONS = setOf("request_resolved", "thread_read")
        private val EXPLICIT_URL_KEYS = listOf("url", "deepLink", "deep_link", "link")
        private val ENV_ID_KEYS = listOf("environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id")
        private val THREAD_ID_KEYS = listOf("threadId", "thread_id", "taskId", "task_id")
        private val BOT_ID_KEYS = listOf("botId", "bot_id")
        private val REQUEST_ID_KEYS = listOf("requestId", "request_id", "decisionId", "decision_id", "handoffId", "handoff_id")
        private val ARTIFACT_ID_KEYS = listOf("artifactId", "artifact_id")
        private val PROJECT_ID_KEYS = listOf("projectId", "project_id")
        private val REPO_KEYS = listOf("repository", "repo")
        private val PR_NUMBER_KEYS = listOf("prNumber", "pr_number", "pullRequestNumber", "number")
        private val VERSION_KEYS = listOf("version", "artifactVersion")
        private val MACHINE_LABEL_KEYS = listOf("machineLabel", "machine_label", "environmentName")

        internal fun flattenNotificationPayload(raw: Map<String, String>): Map<String, String> {
            val out = LinkedHashMap<String, String>()
            for (container in listOf("data", "goat")) {
                val nested = raw[container]?.trim() ?: continue
                if (nested.startsWith("{") && nested.endsWith("}")) {
                    runCatching { JSONObject(nested) }.getOrNull()?.let { obj ->
                        val keys = obj.keys()
                        while (keys.hasNext()) {
                            val k = keys.next()
                            if (!obj.isNull(k)) {
                                val v = obj.opt(k)?.toString()?.trim().orEmpty()
                                if (v.isNotEmpty()) out[k] = v
                            }
                        }
                    }
                }
            }
            for ((k, v) in raw) {
                val trimmed = v.trim()
                if (trimmed.isNotEmpty()) out[k] = trimmed
            }
            return out
        }

        private fun validOpaqueId(raw: String?): String? {
            val s = raw?.trim().orEmpty()
            if (s.isEmpty() || s.length > 256) return null
            if (s == "." || s == ".." || s.contains("..")) return null
            if (s.any { it.isWhitespace() || it.isISOControl() || it == '\\' }) return null
            return s
        }

        private fun firstOpaqueId(payload: Map<String, String>, keys: List<String>): String? =
            keys.firstNotNullOfOrNull { key -> validOpaqueId(payload[key]) }

        private fun firstPositiveInt(payload: Map<String, String>, keys: List<String>): Int? =
            keys.firstNotNullOfOrNull { key -> payload[key]?.trim()?.toIntOrNull()?.takeIf { it > 0 } }

        private fun buildQuery(params: List<Pair<String, String?>>): String {
            val pairs = params.mapNotNull { (k, v) ->
                val clean = v?.trim()?.takeIf { it.isNotEmpty() } ?: return@mapNotNull null
                "${encodeUriPart(k)}=${encodeUriPart(clean)}"
            }
            return if (pairs.isEmpty()) "" else "?" + pairs.joinToString("&")
        }

        /** True when a push payload is a silent dismissal (`dismiss`, `notification_dismissed`, `request_resolved`, `thread_read`). */
        fun isSilentNotificationDismiss(data: Map<String, String>): Boolean {
            val payload = flattenNotificationPayload(data)
            val kind = (payload["type"] ?: payload["kind"]).orEmpty().trim().lowercase()
            if (kind in SILENT_DISMISS_KINDS) return true
            val reason = payload["reason"].orEmpty().trim().lowercase()
            return reason in SILENT_DISMISS_REASONS
        }

        private fun isBlockedNotificationPath(rawPath: String): Boolean {
            val trimmed = rawPath.trim('/').lowercase()
            if (trimmed.isEmpty() || RustDeepLinkRouterBridge.isBlockedPath(trimmed)) return true
            val expoIdx = trimmed.indexOf("/--/")
            if (expoIdx >= 0) {
                val afterExpo = trimmed.substring(expoIdx + 4)
                if (afterExpo.isEmpty() || RustDeepLinkRouterBridge.isBlockedPath(afterExpo)) return true
            }
            return false
        }

        /**
         * Validates and normalizes an explicit `url` / `deepLink` field from a push notification.
         * Accepts this build's allowed app schemes (`GoatDeepLink.schemes`) or a safe relative path
         * (`/threads/env/tid`, `/decisions`, `/artifacts/env/id`, `/bot?...`). Fails closed on
         * blocked approval links, dangerous schemes, userinfo (`@`), control/CRLF chars, path
         * traversal, or unroutable URLs without conflating Rust's narrower route table with blocks.
         */
        internal fun validateNotificationExplicitUrl(rawUrl: String): String? {
            val trimmed = rawUrl.trim()
            if (trimmed.isEmpty() || trimmed.any { it.isISOControl() || it == '\\' }) return null
            val lower = trimmed.lowercase()
            if (lower.contains("%0d") || lower.contains("%0a") || lower.contains("%5c") || lower.contains("%252e")) {
                return null
            }
            val candidate = when {
                trimmed.startsWith("/") -> {
                    if (trimmed.startsWith("//")) return null
                    val pathPart = trimmed.substringBefore('#').substringBefore('?')
                    if (pathPart.contains('@') || isBlockedNotificationPath(pathPart)) return null
                    "${appScheme}://${trimmed.removePrefix("/")}"
                }
                trimmed.contains("://") -> {
                    val scheme = trimmed.substringBefore("://").lowercase()
                    if (scheme !in schemes) return null
                    val body = trimmed.substringAfter("://").substringBefore('#').substringBefore('?')
                    if (body.isEmpty() || body.contains('@') || isBlockedNotificationPath(body)) return null
                    trimmed
                }
                else -> return null
            }
            if (parse(candidate) == null) return null
            return candidate
        }

        /**
         * Converts an FCM/local push payload map into a canonical, security-validated deep-link URL
         * matching RN (`doorbell.ts`, `notificationPayload.ts`) and iOS (`GoatDeepLink.fromNotificationUserInfo`).
         * Returns `null` for silent dismissals, blocked URLs, or payloads with no routable target.
         */
        fun buildNotificationDeepLinkUrl(data: Map<String, String>): String? {
            if (isSilentNotificationDismiss(data)) return null
            val payload = flattenNotificationPayload(data)
            val kind = payload["kind"].orEmpty().trim().lowercase()
            if (kind == "settings_test") return null

            for (urlKey in EXPLICIT_URL_KEYS) {
                val rawUrl = payload[urlKey]?.trim()
                if (!rawUrl.isNullOrEmpty()) {
                    return validateNotificationExplicitUrl(rawUrl)
                }
            }

            val rawEnv = firstOpaqueId(payload, ENV_ID_KEYS)
            val rawThread = firstOpaqueId(payload, THREAD_ID_KEYS)
            val parsedScoped = rawThread?.let { HostScopedThreadId.parse(it, rawEnv.orEmpty()) }
            val resolvedEnv = rawEnv
                ?: parsedScoped?.environmentId?.takeIf { it.isNotEmpty() }
            val normalizedThread = rawThread?.let { tid ->
                if (resolvedEnv != null) RustWave2WireAndFindAdapter.unwrapThreadId(tid, resolvedEnv)
                else parsedScoped?.threadId?.takeIf { it.isNotEmpty() } ?: tid
            }?.takeIf { validOpaqueId(it) != null }
            val botId = firstOpaqueId(payload, BOT_ID_KEYS)
            val requestId = firstOpaqueId(payload, REQUEST_ID_KEYS)
            val artifactId = firstOpaqueId(payload, ARTIFACT_ID_KEYS)
            val projectId = firstOpaqueId(payload, PROJECT_ID_KEYS)
            val repository = payload.let { p -> REPO_KEYS.firstNotNullOfOrNull { k -> p[k]?.trim()?.takeIf { it.isNotEmpty() && !it.contains("..") && it.none(Char::isISOControl) } } }
            val prNumber = firstPositiveInt(payload, PR_NUMBER_KEYS)
            val version = firstPositiveInt(payload, VERSION_KEYS)
            val machineLabel = MACHINE_LABEL_KEYS.firstNotNullOfOrNull { k -> payload[k]?.trim()?.takeIf { it.isNotEmpty() && it.length <= 128 && it.none(Char::isISOControl) } }

            fun threadUrl(): String? {
                val env = resolvedEnv ?: return null
                val tid = normalizedThread ?: return null
                val q = buildQuery(listOf("requestId" to requestId))
                return "${appScheme}://threads/${encodeUriPart(env)}/${encodeUriPart(tid)}$q"
            }

            return when (kind) {
                "artifact" -> when {
                    resolvedEnv != null && artifactId != null -> {
                        val q = buildQuery(listOf("version" to version?.toString(), "machineLabel" to machineLabel))
                        "${appScheme}://artifacts/${encodeUriPart(resolvedEnv)}/${encodeUriPart(artifactId)}$q"
                    }
                    else -> threadUrl() ?: "${appScheme}://library"
                }
                "pr", "pull_request", "pull-request" -> when {
                    resolvedEnv != null && projectId != null && repository != null && prNumber != null ->
                        "${appScheme}://pull-requests/${encodeUriPart(resolvedEnv)}/${encodeUriPart(projectId)}/${encodeUriPart(repository)}/$prNumber"
                    resolvedEnv != null && normalizedThread != null ->
                        "${appScheme}://threads/${encodeUriPart(resolvedEnv)}/${encodeUriPart(normalizedThread)}/pull-requests"
                    else -> "${appScheme}://pull-requests"
                }
                "bot_reply", "goat-bot-attention" -> when {
                    botId != null -> {
                        val q = buildQuery(listOf("botId" to botId, "rosterEnvironmentId" to resolvedEnv))
                        "${appScheme}://bot$q"
                    }
                    else -> threadUrl() ?: "${appScheme}://bot"
                }
                "decision", "handoff" -> {
                    threadUrl() ?: "${appScheme}://decisions${buildQuery(listOf("requestId" to requestId, "environmentId" to resolvedEnv, "kind" to kind))}"
                }
                "needs_you" -> {
                    threadUrl() ?: "${appScheme}://decisions${buildQuery(listOf("requestId" to requestId, "environmentId" to resolvedEnv))}"
                }
                "turn_completed", "turn_failed" -> {
                    threadUrl() ?: "${appScheme}://threads"
                }
                else -> when {
                    resolvedEnv != null && artifactId != null && normalizedThread == null -> {
                        val q = buildQuery(listOf("version" to version?.toString(), "machineLabel" to machineLabel))
                        "${appScheme}://artifacts/${encodeUriPart(resolvedEnv)}/${encodeUriPart(artifactId)}$q"
                    }
                    threadUrl() != null -> threadUrl()
                    botId != null -> "${appScheme}://bot${buildQuery(listOf("botId" to botId, "rosterEnvironmentId" to resolvedEnv))}"
                    requestId != null -> "${appScheme}://decisions${buildQuery(listOf("requestId" to requestId, "environmentId" to resolvedEnv))}"
                    else -> null
                }
            }
        }

        /** Parses a notification payload map directly into a typed [GoatDeepLink], or `null` if unroutable/blocked. */
        fun fromNotificationData(data: Map<String, String>): GoatDeepLink? =
            buildNotificationDeepLinkUrl(data)?.let(::parse)
    }
}

/** Counts link deliveries to an open pairing form (appLinking.ts:184). */
private val pairingFormLinkDelivery = AtomicInteger(0)

internal fun GoatRoute.pairingParams(): GoatRouteParams = when (this) {
    is GoatRoute.Pair -> params
    is GoatRoute.ConnectionsNew -> params
    is GoatRoute.SettingsPage -> params
    else -> GoatRouteParams.None
}

internal fun GoatRoute.withPairingParams(params: GoatRouteParams): GoatRoute = when (this) {
    is GoatRoute.Pair -> copy(params = params)
    is GoatRoute.ConnectionsNew -> copy(params = params)
    is GoatRoute.SettingsPage -> copy(params = params)
    else -> this
}

/**
 * Applies a parsed link with RN's Android link actions (App.tsx:238-249). Cold and warm links behave the
 * same here: RN opens a cold link over `Home` (`initialRouteName: "Home"`, App.tsx:234).
 */
fun GoatNavigator.open(link: GoatDeepLink): Boolean {
    // A link from outside the app may name any RN route. One whose screen is not registered opens nothing and
    // leaves the stack as it is, in every build; it is not an in-app call to a missing screen (pass-3 N1-05).
    if (linkRoutes(link).any { !canDraw(it) }) return false
    pairingFormLinkTarget(link)?.let { linked ->
        // A pairing link while the pairing form is on top refills that form (pairingFormLinkAction, appLinking.ts:186-206).
        val top = stack.last()
        val delivery = pairingFormLinkDelivery.incrementAndGet().toString()
        val params = GoatRouteParams(linked.pairingParams().values + ("linkDelivery" to delivery))
        state.setStack(stack.dropLast(1) + top.copy(route = top.route.withPairingParams(params)))
        return true
    }
    return when (link) {
        is GoatDeepLink.Tab -> {
            // RN resets to the existing Home with that tab and nothing above it (appLinking.ts:100-119).
            state.setStack(emptyList())
            state.selectedTab = link.tab
            true
        }
        GoatDeepLink.SettingsTab -> {
            val list = stack.firstOrNull { it.route.name == GoatRouteName.Settings } ?: state.entry(GoatRoute.Settings)
            state.setStack(listOf(list))
            true
        }
        // Over the Settings list; on its own until the list registers (pass-6 N7-501).
        is GoatDeepLink.SettingsPage -> if (canDraw(GoatRoute.Settings)) openSettings(link.page) else navigate(link.page)
        is GoatDeepLink.Detail -> selectDetail(link.route)
        is GoatDeepLink.Draft -> {
            val then = link.then
            if (!selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(link.draft)))) return false
            then == null || navigate(then)
        }
        is GoatDeepLink.Route -> navigate(link.route)
    }
}

/** Every route [link] would put on the stack. */
private fun linkRoutes(link: GoatDeepLink): List<GoatRoute> = when (link) {
    is GoatDeepLink.Tab -> emptyList()
    GoatDeepLink.SettingsTab -> listOf(GoatRoute.Settings)
    is GoatDeepLink.SettingsPage -> listOf(link.page)
    is GoatDeepLink.Detail -> listOf(link.route)
    is GoatDeepLink.Draft -> listOfNotNull(GoatRoute.Thread(GoatThreadTarget.Draft(link.draft)), link.then)
    is GoatDeepLink.Route -> listOf(link.route)
}

/** RN `Linking` entry point: parses and opens an app URL. False for links RN does not route. */
fun GoatNavigator.open(url: String): Boolean {
    val link = GoatDeepLink.parse(url) ?: return false
    return open(link)
}

private fun GoatNavigator.pairingFormLinkTarget(link: GoatDeepLink): GoatRoute? {
    val top = stack.lastOrNull()?.route ?: return null
    if (top.name !in GoatDeepLink.PAIRING_ROUTES) return null
    val linked = when (link) {
        is GoatDeepLink.Route -> link.route
        is GoatDeepLink.SettingsPage -> link.page
        is GoatDeepLink.Draft -> link.then
        else -> null
    }
    return linked?.takeIf { it.name in GoatDeepLink.PAIRING_ROUTES }
}
