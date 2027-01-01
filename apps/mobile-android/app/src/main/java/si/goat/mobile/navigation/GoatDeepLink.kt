package si.goat.mobile.navigation

import java.net.URLEncoder
import java.util.concurrent.atomic.AtomicInteger
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.ffi.DirectAppLinkUniFfi
import si.goat.mobile.core.ffi.DirectWave19BinaryWsAndPushUniFfi
import si.goat.mobile.core.ffi.RustAppLink
import si.goat.mobile.core.ffi.RustCanonicalPushRoute
import si.goat.mobile.core.ffi.RustNormalizedPushNotification
import si.goat.mobile.core.push.RustPushPlatform

private const val MAX_NOTIFICATION_URL_LENGTH = 2048

/** What an app link or a push opens. Rust checks and reads both, this maps them to screens. */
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

    /** Canonical push metadata + deep-link resolved of a push. */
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

        /** GOAT's own sites, as in Rust `links/parser.rs`. */
        internal val ownSites = setOf("app.trygoat.ai", "nightly.app.trygoat.ai", "trygoat.ai", "app.goat.si", "goat.si", "www.goat.si")

        /** Sites that only pair, as in Rust `PEN_PAIRING_HOSTS`. */
        internal val pairingSites = setOf("goat2.app", "pair.goat.si")
        val appScheme: String get() = BuildConfig.APP_SCHEME
        internal val PAIRING_ROUTES = setOf(GoatRouteName.Pair, GoatRouteName.ConnectionsNew, GoatRouteName.SettingsEnvironmentNew)
        private val PAIRING_TARGET_KEYS = setOf("routeFor", "preferRoute", "intent", "replaceEnvironmentId")

        /** Whether this build can read links at all. A check that has to refuse what it cannot read asks for it. */
        internal val isReadable: Boolean by lazy { DirectAppLinkUniFfi.read("goat2://inbox") != null }

        @Volatile
        internal var directPushNormalizer: (RustPushPlatform?, Map<String, String>) -> RustNormalizedPushNotification? =
            DirectWave19BinaryWsAndPushUniFfi::normalizePushPayloadMap

        internal fun resetPushNormalizerForTests() {
            directPushNormalizer = DirectWave19BinaryWsAndPushUniFfi::normalizePushPayloadMap
        }

        private fun schemeOf(url: String): String = url.trim().substringBefore(':', "").lowercase()

        /** The page of a link of this build's schemes. Rust checks the link, and without the core none opens. */
        fun parse(url: String): GoatDeepLink? = if (schemeOf(url) in schemes) DirectAppLinkUniFfi.read(url)?.let(::link) else null

        /** Parses an incoming OS link: one of this build's schemes, or an `https://` App Link of [ownSites] (`U-P0-11`). */
        fun parseAppLink(url: String): GoatDeepLink? = parse(url) ?: parseHttpsAppLink(url)

        fun parseHttpsAppLink(url: String): GoatDeepLink? = if (schemeOf(url) == "https") DirectAppLinkUniFfi.read(url)?.let(::link) else null

        /** Whether Rust refuses the web address of a page of [ownSites]. Without the core it is always so. */
        internal fun isRefused(url: String): Boolean = DirectAppLinkUniFfi.read(url) == null

        /** The same page under [appScheme], or null for a web link that opens nothing here. */
        fun normalizeHttpsAppLink(rawUrl: String): String? {
            if (schemeOf(rawUrl) != "https") return null
            val page = DirectAppLinkUniFfi.read(rawUrl) ?: return null
            return link(page)?.let { "$appScheme://" + page.address }
        }

        /** A path of the app, without scheme. */
        fun parsePath(path: String): GoatDeepLink? = parse("goat2://" + path.trim('/'))

        private fun link(page: RustAppLink): GoatDeepLink? {
            val path = page.path
            if (path.size == 1) WorkspaceTab.entries.firstOrNull { it.route == path[0] }?.let { return Tab(it) }
            if (path.size >= 2 && path[0] == "new" && path[1] == "draft") return draftLink(path, page.query)
            val match = GoatLinkMatcher.match(path) ?: return null
            val route = withoutPairingTarget(GoatLinkMatcher.route(match, page.query, page.prompt) ?: return null)
            return when {
                route.name == GoatRouteName.Settings -> SettingsTab
                route.name in GoatNavigator.WORKSPACE_PAGES -> Detail(route)
                route.name.isSettingsPage -> SettingsPage(route)
                route.name == GoatRouteName.Decisions -> Route(route).apply { decisionTarget = GoatDecisionTarget.from(page.query) }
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

        private fun encodeUriPart(value: String): String = URLEncoder.encode(value, Charsets.UTF_8.name()).replace("+", "%20")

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

        private fun buildQuery(params: List<Pair<String, String?>>): String {
            val pairs = params.mapNotNull { (k, v) -> v?.trim()?.takeIf(String::isNotEmpty)?.let { "${encodeUriPart(k)}=${encodeUriPart(it)}" } }
            return if (pairs.isEmpty()) "" else "?" + pairs.joinToString("&")
        }

        /** A link of a push or a widget that this build can open. It may leave out the scheme. */
        internal fun validateNotificationExplicitUrl(rawUrl: String): String? {
            val url = rawUrl.trim()
            return when {
                url.length > MAX_NOTIFICATION_URL_LENGTH -> null
                schemeOf(url) == "https" -> normalizeHttpsAppLink(url)
                url.startsWith("/") && !url.startsWith("//") -> "$appScheme:/$url".takeIf { parse(it) != null }
                else -> url.takeIf { parse(it) != null }
            }
        }

        fun isSilentNotificationDismiss(data: Map<String, String>): Boolean =
            directPushNormalizer(RustPushPlatform.FCM, data)?.route is RustCanonicalPushRoute.SilentDismiss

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
            val unwrapped = RustWave2WireAndFindAdapter.unwrapThreadId(rawThread, env).ifEmpty { return null }
            return "${appScheme}://threads/${encodeUriPart(env)}/${encodeUriPart(unwrapped)}${buildQuery(listOf("requestId" to reqId))}"
        }

        /**
         * The thread of a bot alert when it names one: a bot has several chats, and [GoatNavigator] opens the one with that
         * thread. The bot alone would open its main chat.
         */
        private fun botDeepLink(env: String?, thread: String?, reqId: String?, bot: String?): String =
            threadDeepLink(env, thread, reqId)
                ?: if (bot != null) "${appScheme}://bot${buildQuery(listOf("botId" to bot, "rosterEnvironmentId" to env))}" else "${appScheme}://bot"

        /** What a push opens and names. Null when Rust refuses it, and without the core. */
        internal fun resolvePushNotification(data: Map<String, String>): ResolvedPushNotification? {
            val push = directPushNormalizer(RustPushPlatform.FCM, data) ?: return null
            val details = push.details
            val environmentId = push.environmentId ?: push.machineId
            fun resolved(route: RenderedRoute, isSilentDismiss: Boolean = false) = ResolvedPushNotification(
                isSilentDismiss, route.url, alertKindFor(push.kind), route.envId ?: environmentId, route.threadId, push.eventId, route.botId, route.reqId,
                route.artifactId, details.projectId, route.repo, route.prNum, details.version?.toString(), details.machineLabel, details.explicitUrl, details.preview,
            )
            if (push.route is RustCanonicalPushRoute.SilentDismiss) {
                return resolved(RenderedRoute(null, null, null, null, null, push.requestId, push.botId, push.threadId), isSilentDismiss = true)
            }
            // Rust reads the links of every build. This one opens its own.
            val scheme = details.explicitUrl?.takeUnless { it.startsWith("/") }?.let(::schemeOf)
            if (scheme != null && scheme != "https" && scheme !in schemes) return null
            return resolved(renderCanonicalRoute(push)).takeIf { it.deepLinkUrl != null && parse(it.deepLinkUrl) != null }
        }

        private data class RenderedRoute(val url: String?, val envId: String?, val artifactId: String?, val repo: String?, val prNum: String?, val reqId: String?, val botId: String?, val threadId: String?)

        private fun renderCanonicalRoute(norm: RustNormalizedPushNotification): RenderedRoute {
            val (_, projectId, version, machineLabel) = norm.details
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
                        if (pEnv != null) RustWave2WireAndFindAdapter.unwrapThreadId(tid, pEnv).ifEmpty { null } else null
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
                    val u = if (aEnv != null) "${appScheme}://artifacts/${encodeUriPart(aEnv)}/${encodeUriPart(r.artifactId)}${buildQuery(listOf("version" to version?.toString(), "machineLabel" to machineLabel))}"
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
                    val u = "$appScheme://settings" + r.section?.let { "/" + encodeUriPart(it) }.orEmpty()
                    RenderedRoute(u, env, null, null, null, norm.requestId, norm.botId, norm.threadId)
                }
                is RustCanonicalPushRoute.Page -> RenderedRoute("$appScheme://" + r.address, env, null, null, null, norm.requestId, norm.botId, norm.threadId)
                is RustCanonicalPushRoute.SilentDismiss, is RustCanonicalPushRoute.Ignore -> RenderedRoute(null, null, null, null, null, null, null, null)
            }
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
    if (asksUnsavedForm { open(link) }) return true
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
    if (linkRoutes(link).all { canDraw(it) } && asksUnsavedForm { open(url) }) return true
    return open(link).also { if (it) rememberLink(known, link.singleRoute()) }
}

private fun GoatNavigator.pairingFormLinkTarget(link: GoatDeepLink): GoatRoute? {
    if (stack.lastOrNull()?.route?.name !in GoatDeepLink.PAIRING_ROUTES) return null
    val linked = when (link) { is GoatDeepLink.Route -> link.route; is GoatDeepLink.SettingsPage -> link.page; is GoatDeepLink.Draft -> link.then; else -> null }
    return linked?.takeIf { it.name in GoatDeepLink.PAIRING_ROUTES }
}
