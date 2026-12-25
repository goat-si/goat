package si.goat.mobile.features.settings.bot.connectapps

import java.text.Normalizer
import si.goat.mobile.features.settings.bot.ConnectorAuthMode
import si.goat.mobile.features.settings.bot.SettingsConnectorApprovalKind

/** Turns the computer's answer into what the screen shows. The shared Rust core can take this place without a change to the screen. */
internal fun interface ConnectAppsProjector {
    fun project(input: ConnectAppsInput, local: ConnectAppsLocal): ConnectAppsView
}

/** The rules for Connect apps, with no Android and no text in them: only names, states and ids come out. */
internal object ConnectAppsProjection : ConnectAppsProjector {
    override fun project(input: ConnectAppsInput, local: ConnectAppsLocal): ConnectAppsView {
        val catalog = input.catalog.filter { it.ready && it.authMode != ConnectorAuthMode.PHASE2 }.distinctBy { it.id }
        val taken = HashSet<String>()
        val known = catalog.map { entry ->
            val channel = entry.channelPlatform?.let { platform -> input.channels.firstOrNull { it.platform == platform } }
            val installed = if (entry.channelPlatform != null) null else input.installed.firstOrNull { it.presetId == entry.id } ?: input.installed.firstOrNull { it.id == entry.id }
            installed?.let { taken += it.id }
            appOf(entry, installed, channel, input, local)
        }
        // An older computer sends no catalog, so its channels are listed on their own.
        val channels = input.channels.filter { channel -> catalog.none { it.channelPlatform == channel.platform } }.map { channel ->
            appOf(CatalogApp(channel.platform, channel.name, authMode = ConnectorAuthMode.CHANNEL, channelPlatform = channel.platform), null, channel, input, local)
        }
        val listed = known + channels
        // A connector can carry the name of a channel, such as "slack". It is an app of its own and gets an ID of its own.
        val others = input.installed.filter { it.id !in taken }.distinctBy { it.id }.map { app ->
            appOf(null, app, null, input, local, id = if (listed.any { it.id == app.id }) "connector:${app.id}" else app.id)
        }
        // Set up and only out of reach right now. An older computer names no accounts for it.
        val setUp = input.installed.filter { it.setupState in SET_UP }.mapTo(HashSet()) { it.id }
        val apps = (listed + others).map { if (input.googleAppsUnreleased && it.isUnusedGoogleApp && it.connectorId !in setUp) it.copy(isUnlisted = true) else it }
        val recommended = recommended(input, apps)
        return ConnectAppsView(
            apps = apps,
            connectedCount = apps.count { it.state == ConnectAppState.CONNECTED },
            showReauthDot = apps.any { it.needsReauth || (it.state == ConnectAppState.SIGN_IN_AGAIN && it.action != ConnectAppAction.UNAVAILABLE) },
            topics = ConnectAppTopic.entries.filter { topic -> apps.any { it.topic == topic && it.action != ConnectAppAction.UNAVAILABLE } },
            recommendedIds = recommended,
            featuredIds = featured(catalog, apps).filter { it !in recommended },
        )
    }

    /**
     * Nobody signed in to it and nothing about it waits for an answer. One that is connected, was connected before, or asks for
     * something stays, so the person can leave it or say no.
     */
    private val ConnectApp.isUnusedGoogleApp: Boolean
        get() = sharesGoogleData && approval == null && accounts.isEmpty() && !turnedOff && state in NEVER_CONNECTED

    private val SET_UP = setOf("connected", "active", "")

    private val NEVER_CONNECTED = setOf(ConnectAppState.NOT_CONNECTED, ConnectAppState.CONNECTING, ConnectAppState.FAILED, ConnectAppState.CANCELLED)

    private fun appOf(
        entry: CatalogApp?, installed: InstalledApp?, channel: AppChannel?, input: ConnectAppsInput, local: ConnectAppsLocal,
        id: String = entry?.id ?: checkNotNull(installed).id,
    ): ConnectApp {
        val approval = input.approvals.firstOrNull {
            it.kind == SettingsConnectorApprovalKind.INSTALL && it.connectorId.isNotBlank() && (it.connectorId == installed?.id || (entry?.channelPlatform == null && it.connectorId == entry?.id))
        }
        val sharesGoogleData = entry?.googleWorkspace == true || installed?.googleWorkspace == true
        val googleShut = sharesGoogleData && (!input.googleConnectionsOpen || local.googleRulingMissing)
        val closed = googleShut || entry != null && (entry.unavailable || (entry.id in KNOWN_UNAVAILABLE && input.catalog.none { it.topic != null || it.featured != null }))
        val host = hostState(installed, channel, closed)
        val state = when {
            approval != null || host == ConnectAppState.PENDING_APPROVAL -> ConnectAppState.PENDING_APPROVAL
            id in local.connecting -> ConnectAppState.CONNECTING
            host == ConnectAppState.NEEDS_RECONSENT || host == ConnectAppState.CONNECTED -> host
            id in local.failed -> ConnectAppState.FAILED
            id in local.cancelled -> ConnectAppState.CANCELLED
            else -> host
        }
        val signIn = signInModeOf(entry, installed)
        val canInstall = installed == null && channel == null && entry != null && entry.channelPlatform == null && input.phoneCanInstallCatalog &&
            !entry.macOnly && entry.authMode != ConnectorAuthMode.LOCAL_STDIO
        val turnedOff = installed != null && isTurnedOff(installed)
        val hasOwnClient = installed != null && installed.id in input.ownClientIds
        // Someone who has it connected, or has something to decide, keeps that.
        // Allowing a Google app more, or letting a bot add one, is a new connection too, so only one that works is kept.
        val unavailable = if (googleShut) host != ConnectAppState.CONNECTED
        else closed && approval == null && host !in setOf(ConnectAppState.CONNECTED, ConnectAppState.NEEDS_RECONSENT, ConnectAppState.PENDING_APPROVAL)
        val reconfirm = state == ConnectAppState.CONNECTED && id in local.reconfirm && !googleShut
        // An app that is closed here, a Google one above all, keeps working with its other account and offers no sign-in.
        val needsReauth = state == ConnectAppState.CONNECTED && installed?.needsReauth == true && !closed
        return ConnectApp(
            id = id,
            name = entry?.name ?: checkNotNull(installed).name,
            state = state,
            action = if (reconfirm) ConnectAppAction.REVIEW else if (unavailable) ConnectAppAction.UNAVAILABLE else if (needsReauth) ConnectAppAction.SIGN_IN_AGAIN else actionOf(state, installed != null, entry?.channelPlatform != null, canInstall, turnedOff, signIn, hasOwnClient),
            reconfirm = reconfirm,
            needsReauth = needsReauth,
            connectorId = installed?.id,
            topic = entry?.let { it.topic ?: KNOWN_TOPICS[it.id] },
            signInMode = signIn,
            channelPlatform = entry?.channelPlatform,
            accounts = installed?.accounts.orEmpty(),
            failureDetail = installed?.healthDetail?.takeIf { state == ConnectAppState.FAILED && host == ConnectAppState.FAILED },
            approval = approval,
            turnedOff = turnedOff,
            macOnly = entry?.macOnly == true,
            custom = entry == null,
            canInstall = canInstall && !unavailable,
            reviewTools = if (state == ConnectAppState.NEEDS_RECONSENT) input.reviewTools[installed?.id].orEmpty() else emptyList(),
            hasOwnClient = hasOwnClient,
            unavailable = closed,
            sharesGoogleData = sharesGoogleData,
            disconnectOnComputer = sharesGoogleData && input.googleDisconnectNeedsComputer,
            surfaceHash = installed?.surfaceHash.orEmpty(),
            // The account that is signed out, else the one the app uses. Without an ID the computer means the one named "default".
            signedOutAccountId = installed?.accounts?.let { all -> all.firstOrNull { it.needsSignIn } ?: all.firstOrNull { it.isDefault } }?.id?.takeIf { it != "default" },
        )
    }

    private fun isTurnedOff(app: InstalledApp) = app.setupState == "disabled" || (!app.enabled && app.setupState != "pending_approval")

    /**
     * What the computer says on its own. For an app that is [closed] the shared core gives the reason it is closed in place of the sign-out, so
     * the accounts say that nobody is signed in any more.
     */
    private fun hostState(app: InstalledApp?, channel: AppChannel?, closed: Boolean): ConnectAppState {
        if (channel != null) return if (channel.connected) ConnectAppState.CONNECTED else ConnectAppState.NOT_CONNECTED
        if (app == null) return ConnectAppState.NOT_CONNECTED
        val setUp = app.setupState in SET_UP
        return when {
            app.setupState == "pending_approval" -> ConnectAppState.PENDING_APPROVAL
            isTurnedOff(app) -> ConnectAppState.NOT_CONNECTED
            app.signedOut || (closed && app.accounts.isNotEmpty() && app.accounts.all { it.needsSignIn }) -> ConnectAppState.SIGN_IN_AGAIN
            app.setupState == "needs_reconsent" || app.health == "needs_reconsent" -> ConnectAppState.NEEDS_RECONSENT
            app.failed || app.setupState == "failed" -> ConnectAppState.FAILED
            app.setupState in setOf("installing", "auth_in_progress", "verifying") -> ConnectAppState.CONNECTING
            setUp && app.health == "needs_auth" -> ConnectAppState.SIGN_IN_AGAIN
            setUp && app.health in setOf("degraded", "refused", "unreachable", "stopped") -> ConnectAppState.FAILED
            setUp -> ConnectAppState.CONNECTED
            else -> ConnectAppState.NOT_CONNECTED
        }
    }

    private fun signInModeOf(entry: CatalogApp?, installed: InstalledApp?): ConnectSignInMode = when {
        entry?.channelPlatform != null -> ConnectSignInMode.NONE
        entry?.managedClient == true -> ConnectSignInMode.ONE_TAP
        entry?.authMode == ConnectorAuthMode.OAUTH_BYO_CLIENT_ID -> ConnectSignInMode.GUIDED_CLIENT
        installed?.oauth == true || entry?.authMode in setOf(ConnectorAuthMode.OAUTH_DCR, ConnectorAuthMode.OAUTH_CIMD_OR_BYO) -> ConnectSignInMode.ONE_TAP
        else -> ConnectSignInMode.NONE
    }

    private fun actionOf(
        state: ConnectAppState, installed: Boolean, channel: Boolean, canInstall: Boolean, turnedOff: Boolean, signIn: ConnectSignInMode, hasOwnClient: Boolean,
    ): ConnectAppAction = when (state) {
        ConnectAppState.PENDING_APPROVAL, ConnectAppState.NEEDS_RECONSENT -> ConnectAppAction.REVIEW
        ConnectAppState.CONNECTING -> ConnectAppAction.CONNECTING
        ConnectAppState.CONNECTED -> ConnectAppAction.MANAGE
        ConnectAppState.SIGN_IN_AGAIN -> ConnectAppAction.SIGN_IN_AGAIN
        ConnectAppState.FAILED, ConnectAppState.CANCELLED -> ConnectAppAction.RETRY
        ConnectAppState.NOT_CONNECTED -> when {
            channel || canInstall || turnedOff -> ConnectAppAction.CONNECT
            !installed -> ConnectAppAction.ADD_ON_COMPUTER
            signIn == ConnectSignInMode.GUIDED_CLIENT && !hasOwnClient -> ConnectAppAction.SET_UP
            signIn != ConnectSignInMode.NONE -> ConnectAppAction.SIGN_IN
            else -> ConnectAppAction.RETRY
        }
    }

    private fun recommended(input: ConnectAppsInput, apps: List<ConnectApp>): List<String> =
        (input.recommendedIds ?: KNOWN_RECOMMENDED).distinct().filter { id -> apps.any { it.id == id && it.state != ConnectAppState.CONNECTED && it.action != ConnectAppAction.UNAVAILABLE } }

    private fun featured(catalog: List<CatalogApp>, apps: List<ConnectApp>): List<String> {
        val said = catalog.any { it.featured != null }
        val ids = if (said) catalog.filter { it.featured == true }.map { it.id } else KNOWN_FEATURED
        return ids.filter { id -> apps.any { it.id == id && it.action != ConnectAppAction.UNAVAILABLE } }
    }

    /** Used only for a computer that sends no topic, no featured flag and no recommendations yet. */
    private val KNOWN_TOPICS = mapOf(
        "notion" to ConnectAppTopic.PRODUCTIVITY, "google-calendar" to ConnectAppTopic.PRODUCTIVITY, "google-drive" to ConnectAppTopic.PRODUCTIVITY,
        "google-docs" to ConnectAppTopic.PRODUCTIVITY, "google-sheets" to ConnectAppTopic.PRODUCTIVITY, "google-slides" to ConnectAppTopic.PRODUCTIVITY,
        "gmail" to ConnectAppTopic.COMMUNICATION, "slack" to ConnectAppTopic.COMMUNICATION, "discord" to ConnectAppTopic.COMMUNICATION,
        "telegram" to ConnectAppTopic.COMMUNICATION, "github" to ConnectAppTopic.DEVELOPER, "linear" to ConnectAppTopic.DEVELOPER,
        "sentry" to ConnectAppTopic.DEVELOPER, "supabase" to ConnectAppTopic.DEVELOPER, "cloudflare" to ConnectAppTopic.DEVELOPER,
        "figma" to ConnectAppTopic.DESIGN, "apple-apps" to ConnectAppTopic.DEVICE,
    )
    /** Apps that cannot be connected on a computer too old to say so: their provider has not approved GOAT, or they are not released. */
    private val KNOWN_UNAVAILABLE = setOf("figma", "apple-apps")
    private val KNOWN_RECOMMENDED = listOf("gmail", "google-calendar", "notion")
    private val KNOWN_FEATURED = listOf("google-drive", "slack", "linear")
}

/** What the person narrowed the list to. */
internal data class ConnectAppsFilter(val query: String = "", val topic: ConnectAppTopic? = null, val connectedOnly: Boolean = false)

internal enum class ConnectAppsSectionKind { ATTENTION, RECOMMENDED, FEATURED, MORE, TOPIC, CONNECTED, RESULTS }

internal data class ConnectAppsSection(val kind: ConnectAppsSectionKind, val apps: List<ConnectApp>)

private val ConnectApp.needsAttention: Boolean
    get() = action != ConnectAppAction.UNAVAILABLE && (
        reconfirm || needsReauth || state == ConnectAppState.SIGN_IN_AGAIN || state == ConnectAppState.PENDING_APPROVAL || state == ConnectAppState.NEEDS_RECONSENT ||
            state == ConnectAppState.FAILED
        )

/** The list as sections. [words] gives the translated words of an app, so a search finds what the person reads. */
internal fun ConnectAppsView.sections(filter: ConnectAppsFilter, words: (ConnectApp) -> String): List<ConnectAppsSection> {
    val apps = listed
    val sections = when {
        filter.query.isNotBlank() -> listOf(ConnectAppsSection(ConnectAppsSectionKind.RESULTS, apps.filter { matches(filter.query, it, words(it)) }))
        filter.connectedOnly -> listOf(
            ConnectAppsSection(
                ConnectAppsSectionKind.CONNECTED,
                apps.filter { it.state == ConnectAppState.CONNECTED || (it.installed && it.needsAttention) }.sortedByDescending { it.needsAttention },
            ),
        )
        filter.topic != null -> listOf(ConnectAppsSection(ConnectAppsSectionKind.TOPIC, apps.filter { it.topic == filter.topic }))
        else -> {
            val attention = apps.filter { it.needsAttention }
            val rest = apps - attention.toSet()
            val recommended = recommendedIds.mapNotNull { id -> rest.firstOrNull { it.id == id } }
            val featured = featuredIds.mapNotNull { id -> rest.firstOrNull { it.id == id } }
            listOf(
                ConnectAppsSection(ConnectAppsSectionKind.ATTENTION, attention),
                ConnectAppsSection(ConnectAppsSectionKind.RECOMMENDED, recommended),
                ConnectAppsSection(ConnectAppsSectionKind.FEATURED, featured),
                ConnectAppsSection(ConnectAppsSectionKind.MORE, rest - recommended.toSet() - featured.toSet()),
            )
        }
    }
    return sections.filter { it.apps.isNotEmpty() }
}

/** Names people type in Korean for apps that keep their English name everywhere. */
private val KOREAN_NAMES = mapOf(
    "gmail" to "지메일 구글 메일", "google-calendar" to "구글 캘린더 달력 일정", "google-drive" to "구글 드라이브", "google-docs" to "구글 문서 독스",
    "google-sheets" to "구글 시트 스프레드시트", "google-slides" to "구글 슬라이드 프레젠테이션", "notion" to "노션", "slack" to "슬랙", "discord" to "디스코드",
    "telegram" to "텔레그램", "github" to "깃허브", "linear" to "리니어", "figma" to "피그마", "sentry" to "센트리", "supabase" to "수파베이스",
    "cloudflare" to "클라우드플레어", "apple-apps" to "애플 메모 미리 알림 캘린더 메일 연락처",
)

private fun matches(query: String, app: ConnectApp, words: String): Boolean {
    val haystack = folded(listOf(app.name, app.id, words, KOREAN_NAMES[app.id].orEmpty(), app.accounts.joinToString(" ") { it.label + " " + it.email.orEmpty() }).joinToString(" "))
    val needle = folded(query)
    // A Korean syllable is typed letter by letter: "노ㅅ" is on its way to "노션" and must not empty the list.
    val settled = needle.dropLastWhile { it in 'ㄱ'..'ㅣ' }
    return needle in haystack || (settled.isNotEmpty() && settled != needle && settled in haystack)
}

private fun folded(text: String): String = Normalizer.normalize(text, Normalizer.Form.NFC).lowercase().filterNot { it.isWhitespace() || it == '-' }
