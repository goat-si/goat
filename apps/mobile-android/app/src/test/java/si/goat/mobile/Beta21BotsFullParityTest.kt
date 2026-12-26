package si.goat.mobile

import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import kotlinx.coroutines.Dispatchers
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.goatBotRichContentScope
import si.goat.mobile.features.bots.chat.registerGoatBot
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.bots.proactive.BotBriefingHiddenItems
import si.goat.mobile.features.bots.work.approves
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderCache
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderResolution
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import java.security.MessageDigest
import java.time.Duration
import java.util.Locale
import java.util.concurrent.TimeUnit

/** Beta .21 lane B21-A9: bots parity, driven through the shipped chat screen over the real live client. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h2400dp")
class Beta21BotsFullParityTest {
    private val previousLocale: Locale = Locale.getDefault()
    private val bridge = FakeNativeClientBridge()
    private val lines = JSONArray()
    private var workRows = JSONArray()
    private var briefings = JSONArray()
    private var drafts = JSONArray()
    private var refused: Map<String, String> = emptyMap()
    private var updatedBot: JSONObject? = null
    private var bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-bot")
    private lateinit var client: LiveGoatCoreClient
    private var controller: ActivityController<ComponentActivity>? = null

    @Before
    fun setUp() {
        // An endless loading animation would otherwise run frames forever inside one idle call.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        Locale.setDefault(Locale.US)
    }

    @After
    fun tearDown() {
        controller?.pause()?.stop()?.destroy()
        ThreadHtmlRenderCache.clearForTests()
        BotHostStatusStore.clear("env-1")
        BotBriefingHiddenItems.resetForTests()
        ShadowLooper.idleMainLooper()
        Locale.setDefault(previousLocale)
    }

    private fun idle(count: Int = 10) = repeat(count) {
        ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS)
        // Compose measures new list rows when the window draws, and a paused choreographer draws nothing.
        composeRoots().forEach { it.measureAndLayoutForTest() }
    }

    private fun nodes(): List<SemanticsNode> =
        composeRoots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }

    private fun composeRoots(): Set<ViewRootForTest> {
        val roots = LinkedHashSet<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots.add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        controller?.let { walk(it.get().window.decorView) }
        ShadowDialog.getShownDialogs().filter { it.isShowing }.mapNotNull { it.window?.decorView }.forEach(::walk)
        return roots
    }

    private fun SemanticsNode.labels(): List<String> =
        config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            listOfNotNull(config.getOrNull(SemanticsProperties.EditableText)?.text)

    private fun texts(): List<String> = nodes().flatMap { it.labels() }

    private fun shows(text: String) = assertTrue("Expected '$text' in ${texts()}", text in texts())

    private fun hides(text: String) = assertFalse("'$text' must not show", text in texts())

    /** Taps the last clickable node that shows [label] itself or through a child. */
    private fun tap(label: String) {
        val named = nodes().filter { label in it.labels() }
        assertTrue("No '$label' on screen; saw ${texts()}", named.isNotEmpty())
        val node = named.mapNotNull { shown ->
            generateSequence(shown) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
        }.lastOrNull()
        assertNotNull("'$label' has no click action", node)
        assertFalse("'$label' is disabled", node!!.config.contains(SemanticsProperties.Disabled))
        node.config[SemanticsActions.OnClick].action!!.invoke()
        idle()
    }

    private fun type(fieldLabel: String, text: String) {
        val field = nodes().lastOrNull { fieldLabel in it.labels() && it.config.getOrNull(SemanticsActions.SetText) != null }
        assertNotNull("No '$fieldLabel' field; saw ${texts()}", field)
        field!!.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
        idle()
    }

    private fun sent(method: String): List<JSONObject> =
        bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    private fun proactive(action: String): List<JSONObject> =
        sent("proactive_action").map { it.getJSONObject("action") }.filter { it.getString("action") == action }

    private fun proactiveAnswer(action: JSONObject): Pair<Boolean, String> {
        val body = JSONObject()
        when (action.getString("action")) {
            "list_briefings" -> body.put("briefings", briefings).put("drafts", drafts)
            "prepare_draft_send" -> body.put("draftChallenge", JSONObject().put("draftId", action.getString("draftId"))
                .put("approvalNonce", "nonce-1").put("expiresAtMs", 9_999_999_999_999L).put("channelId", "C42").put("threadTs", "171.5"))
            "dismiss_briefing" -> briefings = JSONArray()
        }
        return true to JSONObject().put("proactive", body).toString()
    }

    private fun answer(req: FakeNativeClientBridge.SentRpc): Pair<Boolean, String> {
        val params = JSONObject(req.paramsJson)
        refused[req.method]?.let { return false to it }
        return when (req.method) {
            "read_page" -> true to JSONObject().put("lines", lines).put("hasMore", false).toString()
            "list_bot_work" -> true to JSONObject().put("botWork", workRows).toString()
            "proactive_action" -> proactiveAnswer(params.getJSONObject("action"))
            "pool_primary_set" -> true to JSONObject()
                .put("poolPrimary", JSONObject().apply { if (params.has("primary")) put("primarySet", params.getString("primary")) }).toString()
            "update_bot" -> true to JSONObject().put("bot", updatedBot ?: bot).toString()
            "bot_channel" -> true to JSONObject().put("botChannel", JSONObject().put("connections", JSONArray()
                .put(JSONObject().put("connectionId", "c1").put("platform", "slack").put("status", "connected")))).toString()
            else -> true to "{}"
        }
    }

    /** Sends [act]'s calls without an answer; the returned function answers the last [method] call. */
    private fun holdAnswer(method: String, act: () -> Unit): (String) -> Unit {
        bridge.rpcResponder = null
        act()
        bridge.rpcResponder = ::answer
        val call = bridge.sentRpcs.last { it.method == method }
        return { json ->
            bridge.emitChange(
                NativeClientChange(
                    NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = call.environmentId, requestId = call.requestId,
                    method = method, ok = true, resultJson = json, revision = 9_000L,
                ),
            )
            idle(20)
        }
    }

    private fun emit(frame: JSONObject) {
        bridge.emitInboundFrame("env-1", "sock-1", frame.toString())
        idle()
    }

    private fun connect() {
        bridge.rpcResponder = ::answer
        client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        emit(JSONObject().put("type", "bot_changed").put("subId", "cards-1").put("bot", bot))
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
    }

    /** The bot's registered destination in the app's navigation host. */
    private fun openRoute() {
        if (!::client.isInitialized) connect()
        val registry = GoatDestinationRegistry()
        registry.registerGoatBot(client)
        registry.register(GoatRouteName.SettingsChannels) { Text("CHANNELS PAGE") }
        registry.register(GoatRouteName.SettingsGoatBot) { Text("GOAT BOT PAGE") }
        registry.register(GoatRouteName.Thread) { Text("THREAD PAGE") }
        registry.register(GoatRouteName.ThreadAttachment) { route ->
            (route as GoatRoute.ThreadAttachment).let { Text("ATTACHMENT ${it.attachmentId} of ${it.ref.threadId}") }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().also { controller = it }.get()
        activity.setContent { GoatNativeTheme { GoatNavigationHost(navigator = navigator) {} } }
        idle()
        navigator.push(GoatRoute.GoatBot(bot.getString("botId"), "env-1"))
        idle(30)
    }

    private fun openChat(openedThreads: MutableList<String> = ArrayList(), authorizer: M4CBiometricAuthorizer? = null) {
        if (!::client.isInitialized) connect()
        val viewModel = GoatBotFullViewModel(service = client.goatBotFull(bot.getString("botId"), "env-1"))
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().also { controller = it }.get()
        activity.setContent {
            GoatNativeTheme {
                val state by viewModel.uiState.collectAsState()
                GoatBotChatScreen(
                    viewModel = viewModel, onBack = {}, onOpenArtifact = null, canOpenThread = { _, _ -> true },
                    onOpenThread = { env, thread -> openedThreads.add("$env/$thread") },
                    richContentScope = goatBotRichContentScope(client, state.snapshot, navigator, viewModel),
                    approvalAuthorizer = authorizer,
                )
            }
        }
        idle(30)
    }

    private fun openHome() {
        tap(bot.getString("name"))
        idle(40)
    }

    private fun fleetMachine(id: String, name: String, online: Boolean) = JSONObject().put("interest", "on").put("status", JSONObject()
        .put("machine", JSONObject().put("nodeId", id).put("name", name)).put("state", if (online) "online" else "offline").put("online", online))

    private fun emitFleet(laptopOnline: Boolean) {
        val machines = JSONArray().put(fleetMachine("env-1", "Studio", true)).put(fleetMachine("node-2", "Laptop", laptopOnline))
        emit(JSONObject().put("type", "fleet").put("subId", "fleet-1").put("snapshot", JSONObject().put("machines", machines)))
    }

    private fun emitPool(answering: String?, primarySet: String? = null, failover: JSONObject? = null) {
        val brain = JSONObject().put("machine", "env-1").put("primary", primarySet ?: "env-1")
        answering?.let { brain.put("answering", it) }
        primarySet?.let { brain.put("primarySet", it) }
        failover?.let { brain.put("failover", it) }
        emit(JSONObject().put("type", "host_status").put("contractsVersion", 1).put("poolBrain", brain).put("executionMachineDefaults", true))
    }

    // ---- P1-13: Pool primary card, failover notice, Auto ----

    @Test
    fun p113_homeShowsWhoAnswersAndSetsThePrimaryThenAuto() {
        connect()
        emitFleet(laptopOnline = true)
        emitPool(answering = "env-1")
        openRoute()
        openHome()
        shows("Primary computer")
        shows("Primary computer · Answering now")
        tap("Choose the primary computer")
        tap("Laptop")
        assertTrue("Asks before it switches", sent("pool_primary_set").isEmpty())
        shows("Make Laptop the primary computer? It answers for the main bot whenever it is awake.")
        tap("Switch")
        assertEquals("node-2", sent("pool_primary_set").single().getString("primary"))
        shows("Laptop is now the primary computer.")

        emitPool(answering = "node-2", primarySet = "node-2")
        tap("Choose the primary computer")
        tap("Auto (the main bot's computer)")
        tap("Switch")
        assertFalse("Auto names no computer", sent("pool_primary_set").last().has("primary"))
        shows("The primary computer is back on Auto.")
    }

    @Test
    fun p113_aSwitchByAnotherPersonEndsTheConfirmation() {
        connect()
        emitFleet(laptopOnline = true)
        emitPool(answering = "env-1", primarySet = "env-1")
        openRoute()
        openHome()
        tap("Choose the primary computer")
        tap("Laptop")
        val answer = holdAnswer("pool_primary_set") { tap("Switch") }
        // The status can arrive before the answer.
        emitPool(answering = "node-2", primarySet = "node-2")
        answer(JSONObject().put("poolPrimary", JSONObject().put("primarySet", "node-2")).toString())
        shows("Laptop is now the primary computer.")
        emitPool(answering = "env-1", primarySet = "env-1")
        hides("Laptop is now the primary computer.")
    }

    @Test
    fun p113_aRefusedSwitchKeepsTheReasonAndRetries() {
        connect()
        emitPool(answering = "env-1", primarySet = "env-1")
        openRoute()
        openHome()
        refused = mapOf("pool_primary_set" to "Hub transfers replace this")
        tap("Choose the primary computer")
        tap("Auto (the main bot's computer)")
        tap("Switch")
        assertTrue("${texts()}", texts().any { it.startsWith("Could not switch the primary computer") })
        refused = emptyMap()
        tap("Try again")
        assertEquals(2, sent("pool_primary_set").size)
        shows("The primary computer is back on Auto.")
    }

    @Test
    fun p113_failoverNoticeNamesTheStandInAndStaysDismissed() {
        connect()
        emitFleet(laptopOnline = false)
        val failover = { id: String -> JSONObject().put("id", id).put("sleepingMachine", "node-2").put("answeredBy", "env-1") }
        openRoute()
        val notice = "Laptop is asleep or offline. Studio answers for the main bot meanwhile."
        hides(notice)
        emitPool(answering = "env-1", primarySet = "node-2", failover = failover("lease-1"))
        shows(notice)
        tap("Dismiss this notice")
        hides(notice)
        emitPool(answering = "env-1", primarySet = "node-2", failover = failover("lease-1"))
        hides(notice)
        emitPool(answering = "env-1", primarySet = "node-2", failover = failover("lease-2"))
        shows(notice)
    }

    @Test
    fun p113_withoutAPoolOrOnAMemberBotNothingIsDrawn() {
        bot = memberBot()
        connect()
        emitPool(answering = "env-1", failover = JSONObject().put("id", "x").put("sleepingMachine", "node-2"))
        openRoute()
        assertFalse("${texts()}", texts().any { "asleep or offline" in it })
        openHome()
        hides("Primary computer")
    }

    // ---- P1-14: member bot editor ----

    private fun memberBot() = JSONObject().put("botId", "scout").put("role", "member").put("name", "Scout")
        .put("purpose", "Watch CI").put("instructions", "Be brief").put("sessionThreadId", "thr-bot")
        .put("face", JSONObject().put("shape", "cat").put("color", "#5C9A57").put("goat", false))

    @Test
    fun p114_editingAMemberSendsOnlyWhatChanged() {
        bot = memberBot()
        openRoute()
        openHome()
        tap("Edit bot")
        idle(30)
        shows("Watch CI")
        shows("Be brief")
        type("Name", "Scout Two")
        type("Instructions", "Be brief and kind")
        tap("Auto-accept edits")
        tap("Final confirmation before external actions")
        tap("Hex")
        tap("Save")
        idle(30)

        val update = sent("update_bot").single()
        assertEquals("scout", update.getString("botId"))
        assertEquals("Scout Two", update.getString("name"))
        assertEquals("Be brief and kind", update.getString("instructions"))
        assertEquals("auto-accept-edits", update.getString("runtimeMode"))
        assertTrue(update.getBoolean("finalConfirm"))
        assertEquals("hex", update.getJSONObject("face").getString("shape"))
        assertEquals("#5C9A57", update.getJSONObject("face").getString("color"))
        assertFalse("An untouched field is not written", update.has("purpose"))
        assertFalse(update.has("defaultWorkMachineId"))
        hides("Runtime mode")
    }

    @Test
    fun p114_workMachineIsChosenAndARefusalKeepsTheForm() {
        bot = memberBot()
        connect()
        emitFleet(laptopOnline = true)
        emitPool(answering = "env-1")
        openRoute()
        openHome()
        tap("Edit bot")
        idle(30)
        shows("Default work machine")
        tap("Laptop")
        refused = mapOf("update_bot" to "no")
        tap("Save")
        shows("Default work machine")
        refused = emptyMap()
        updatedBot = memberBot().put("defaultWorkMachineId", "node-2")
        tap("Save")
        idle(30)
        val update = sent("update_bot").last()
        assertEquals("node-2", update.getString("defaultWorkMachineId"))
        assertFalse(update.has("name"))
        hides("Default work machine")
    }

    @Test
    fun p114_theMainBotHasNoMemberEditor() {
        openRoute()
        openHome()
        hides("Edit bot")
    }

    // ---- P1-15, P1-63: proactive briefing and draft reply ----

    private fun briefing() = JSONObject().put("id", "b1").put("botId", "goat").put("kind", "morning_briefing")
        .put("triggerKind", "schedule").put("createdAtMs", 1L).put("title", "Two things need you").put("summary", "CI and Slack")
        .put("status", "unread")
        .put("provenance", JSONObject().put("triggerKind", "schedule").put("sourcesScanned", JSONArray().put("github"))).put(
            "items",
            JSONArray().put(
                JSONObject().put("causeKey", "pr:42").put("sourceKind", "github").put("title", "CI is red").put("summary", "Lint fails")
                    .put("sourceLabel", "goat/goat #42").put("muteSourceId", "goat/goat").put("threadId", "thr-ci")
                    .put("whySurfaced", "The check failed twice"),
            ).put(
                JSONObject().put("causeKey", "slack:1").put("sourceKind", "slack").put("title", "Ana asked about the release")
                    .put("summary", "").put("sourceLabel", "#eng").put("muteSourceId", "slack:C42").put("draftId", "d1")
                    .put("whySurfaced", "A direct question"),
            ),
        )

    private fun draft() = JSONObject().put("id", "d1").put("briefingId", "b1").put("platform", "slack").put("connectionId", "c1")
        .put("channelId", "C42").put("channelName", "eng").put("authorLabel", "Ana").put("sourceExcerpt", "When do we ship?")
        .put("draftText", "Tomorrow.").put("status", "pending").put("createdAtMs", 1L)

    @Test
    fun p115_aBriefingCanBeDismissed() {
        briefings.put(briefing())
        openChat()
        shows("Two things need you")
        tap("Dismiss briefing")
        assertEquals("b1", proactive("dismiss_briefing").single().getString("briefingId"))
        hides("Two things need you")
    }

    @Test
    fun p115_briefingShowsInChatAndSnoozesMutesAndOpens() {
        briefings.put(briefing())
        val opened = ArrayList<String>()
        openChat(opened)
        shows("Morning briefing")
        shows("Two things need you")
        shows("CI is red")
        tap("Why this fired, CI is red")
        shows("The check failed twice")
        tap("Open thread")
        assertEquals(listOf("env-1/thr-ci"), opened)
        assertEquals("b1", proactive("mark_briefing_read").single().getString("briefingId"))
        tap("Snooze, CI is red")
        tap("1 hour")
        val snooze = proactive("snooze_item").single()
        assertEquals("pr:42", snooze.getString("causeKey"))
        assertTrue(snooze.getLong("untilMs") > System.currentTimeMillis())
        hides("CI is red")
        tap("Mute, Ana asked about the release")
        val mute = proactive("mute_source").single()
        assertEquals("slack", mute.getString("kind"))
        assertEquals("slack:C42", mute.getString("sourceId"))
        assertTrue(mute.getBoolean("muted"))
        hides("Two things need you")
    }

    @Test
    fun p115_aBriefingThatArrivesWhileTheChatIsOpenShows() {
        openChat()
        hides("Two things need you")
        briefings.put(briefing())
        emit(JSONObject().put("type", "proactive_changed").put("subId", "cards-1").put("status", JSONObject().put("unreadCount", 1)))
        idle(20)
        shows("Two things need you")
    }

    @Test
    fun p115_aDraftReplyIsReviewedEditedAndThenSent() {
        briefings.put(briefing())
        drafts.put(draft())
        openChat()
        tap("Draft reply")
        idle(20)
        shows("When do we ship?")
        shows("Tomorrow.")
        shows("Never sent automatically. Review and edit before sending.")
        assertTrue("Review sends nothing", proactive("send_draft").isEmpty())
        type("Draft reply message", "Tomorrow at noon.")
        tap("Send reply")
        val send = proactive("send_draft").single()
        assertEquals("d1", send.getString("draftId"))
        assertEquals("nonce-1", send.getString("approvalNonce"))
        assertEquals("C42", send.getString("expectedChannelId"))
        assertEquals("171.5", send.getString("expectedThreadTs"))
        assertEquals("Tomorrow at noon.", send.getString("text"))
        val digest = MessageDigest.getInstance("SHA-256").digest("Tomorrow at noon.".toByteArray())
        assertEquals(digest.joinToString("") { "%02x".format(it) }, send.getString("approvedTextSha256"))
        hides("Send reply")
    }

    @Test
    fun p115_aDraftReplyCanBeDiscarded() {
        briefings.put(briefing())
        drafts.put(draft())
        openChat()
        tap("Draft reply")
        idle(20)
        tap("Discard")
        assertEquals("d1", proactive("discard_draft").single().getString("draftId"))
        assertTrue(proactive("send_draft").isEmpty())
        hides("Send reply")
    }

    // ---- P1-16: html.render pages ----

    @Test
    fun p116_anHtmlRenderPageShowsInTheMainBotChat() {
        val page = JSONObject().put("attachmentId", "att-html").put("title", "Latency chart")
        val item = JSONObject().put("id", "item-html").put("type", "dynamic_tool").put("toolName", "html.render").put("status", "completed")
            .put("input", JSONObject().put("title", "Latency")).put("outputMeta", JSONObject().put("htmlRender", page))
        lines.put(JSONObject().put("seq", 3).put("at", "2026-12-22T00:10:00Z").put("type", "item.completed").put("runId", "run-1").put("item", item))
        connect()
        ThreadHtmlRenderCache.put(
            ThreadHtmlRenderCache.cacheKey(ThreadHtmlRenderCache.hostScopeTag(client), "env-1", "thr-bot", "run-1", "item-html"),
            ThreadHtmlRenderResolution.Ready("att-html", "Latency chart", "<div>p95</div>", 200),
        )
        openRoute()
        assertTrue("Expected the page card in ${texts()}", texts().any { "Latency chart" in it })
        assertFalse("The tool call itself stays hidden", texts().any { "html.render" in it })
    }

    // ---- P1-17: sent attachments ----

    @Test
    fun p117_sentPhotosVideosAndFilesOpenFromTheChat() {
        fun file(type: String, id: String, name: String, mime: String, size: Int) =
            JSONObject().put("type", type).put("id", id).put("name", name).put("mimeType", mime).put("sizeBytes", size)
        val files = JSONArray().put(file("image", "att-1", "shot.png", "image/png", 2048))
            .put(file("file", "att-2", "demo.mp4", "video/mp4", 4096)).put(file("file", "att-3", "notes.txt", "text/plain", 3072))
        lines.put(
            JSONObject().put("seq", 2).put("at", "2026-12-22T00:05:00Z").put("type", "input.accepted").put("inputId", "in-1")
                .put("text", "Look at these").put("attachments", files),
        )
        openRoute()
        val seen = texts()
        shows("Look at these")
        assertTrue("The photo is loaded: $seen", seen.any { "shot.png" in it && it != "Attachment shot.png" && it != "shot.png" })
        assertTrue("The video plays: $seen", seen.any { "demo.mp4" in it && it != "Attachment demo.mp4" && it != "demo.mp4" })
        assertTrue("The file keeps its size: $seen", seen.any { "3" in it && "KB" in it })
        val asked = bridge.sentRpcs.joinToString { it.paramsJson }
        assertTrue("The photo's own bytes are requested: $asked", "att-1" in asked)
        tap("notes.txt")
        idle(60)
        shows("ATTACHMENT att-3 of thr-bot")
    }

    // ---- P1-18: approvals of delegated threads ----

    private fun card(id: String, title: String, parent: String?) {
        val card = JSONObject().put("id", id).put("title", title).put("status", "running")
        parent?.let { card.put("parent", JSONObject().put("threadId", it)) }
        emit(JSONObject().put("type", "card_changed").put("subId", "cards-1").put("card", card))
    }

    private fun inboxItem(id: String, thread: String, title: String) = JSONObject().put("id", id).put("source", "pending_request")
        .put("kind", "approval").put("title", title).put("context", "npm publish").put("status", "open")
        .put("createdAt", "2026-12-22T00:00:00Z").put("updatedAt", "2026-12-22T00:00:00Z")
        .put("pending", JSONObject().put("threadId", thread).put("requestId", "req-$id")
            .put("approval", JSONObject().put("kind", "command").put("prompt", "Publish the package")))

    private fun openWithChildApprovals(
        opened: MutableList<String> = ArrayList(),
        authorizer: M4CBiometricAuthorizer? = null,
        more: List<JSONObject> = emptyList(),
    ) {
        if (!::client.isInitialized) connect()
        card("thr-child", "Release worker", "thr-bot")
        card("thr-deep", "Deep worker", "thr-child")
        card("thr-other", "Someone else", null)
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        idle(40)
        openChat(opened, authorizer)
        val items = JSONArray().put(inboxItem("a", "thr-child", "Publish")).put(inboxItem("b", "thr-deep", "Tag"))
            .put(inboxItem("c", "thr-other", "Unrelated"))
        more.forEach(items::put)
        emit(JSONObject().put("type", "inbox").put("subId", "inbox-1").put("items", items))
        idle(20)
    }

    @Test
    fun p118_aChildApprovalIsApprovedInTheBotChatAfterTheBiometricCheck() {
        var outcome: M4CBiometricOutcome = M4CBiometricOutcome.Cancelled
        var prompts = 0
        openWithChildApprovals(authorizer = { prompts++; outcome })
        shows("Approval from Release worker")
        shows("Approval from Deep worker")
        hides("Approval from Someone else")
        hides("Allow session, Release worker")
        tap("Allow once, Release worker")
        assertEquals(1, prompts)
        assertTrue("A cancelled check approves nothing", sent("resolve_request").isEmpty())
        outcome = M4CBiometricOutcome.Authorized
        tap("Allow once, Release worker")
        val answer = sent("resolve_request").single()
        assertEquals("thr-child", answer.getString("threadId"))
        assertEquals("req-a", answer.getString("requestId"))
        assertTrue("Reading a child's request must not open the child", bridge.sentRpcs.none { it.method == "subscribe_thread" && "thr-child" in it.paramsJson })
    }

    @Test
    fun p118_aChildApprovalIsDeclinedWithoutABiometricCheckAndLeavesWhenAnswered() {
        openWithChildApprovals()
        tap("Decline, Deep worker")
        val answer = sent("resolve_request").single()
        assertEquals("thr-deep", answer.getString("threadId"))
        assertEquals("req-b", answer.getString("requestId"))
        emit(JSONObject().put("type", "inbox").put("subId", "inbox-1").put("items", JSONArray().put(inboxItem("a", "thr-child", "Publish"))))
        hides("Approval from Deep worker")
        shows("Approval from Release worker")
    }

    @Test
    fun p118_aLongRequestIsShownToItsEnd() {
        val command = (1..30).joinToString("; ") { "step $it" }
        openWithChildApprovals(more = listOf(inboxItem("long", "thr-child", "Long").put("context", command)))
        val node = nodes().single { command in it.labels() }
        val layouts = ArrayList<TextLayoutResult>()
        node.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(layouts)
        // Robolectric's fonts never wrap, so the limit itself is checked.
        assertEquals("Nothing of the request is cut off", Int.MAX_VALUE, layouts.single().layoutInput.maxLines)
    }

    /** On the real card of the bot chat: whatever way the text was cut, nothing on it allows the request. */
    @Test
    fun p118_aCutRequestOfAWorkerOffersNothingToAllow() {
        val long = "cd /srv/app && " + (1..500).joinToString(" && ") { "cp part-$it dist" }
        fun cut(id: String, title: String, prompt: String?) = inboxItem(id, "thr-$id", title).put("context", prompt.orEmpty())
            .put("from", JSONObject().put("threadId", "thr-$id").put("threadTitle", "$id worker"))
            .put("pending", JSONObject().put("threadId", "thr-$id").put("requestId", "req-$id").apply { if (prompt != null) put("approval", JSONObject().put("kind", "command").put("prompt", prompt)) })
        val items = listOf(
            cut("plain", long.take(200), null), cut("marked", long.take(160).trimEnd() + "…", null), cut("listed", long.take(200), long.take(4_000)),
            cut("middle", long.take(200), long.take(60) + "\n… [70000 bytes left out] …\n" + long.takeLast(60)),
        )
        connect()
        for (id in listOf("plain", "marked", "listed", "middle")) card("thr-$id", "$id worker", "thr-bot")
        openWithChildApprovals(more = items)
        for (id in listOf("plain", "marked", "listed", "middle")) {
            shows("Approval from $id worker")
            shows("Decline, $id worker")
            for (answer in listOf("Allow once", "Allow session", "Always allow")) hides("$answer, $id worker")
        }
        shows("Allow once, Release worker")
    }

    @Test
    fun p118_aRequestThisPhoneCannotAnswerStillPointsToItsWorker() {
        val opened = ArrayList<String>()
        val unanswerable = inboxItem("far", "thr-far", "Deploy").put("from", JSONObject().put("threadId", "thr-far").put("threadTitle", "Far worker"))
            .apply { remove("pending") }
        connect()
        card("thr-far", "Far worker", "thr-bot")
        openWithChildApprovals(opened, more = listOf(unanswerable))
        shows("Approval from Far worker")
        hides("Allow once, Far worker")
        tap("Open worker, Far worker")
        assertEquals(listOf("env-1/thr-far"), opened)
    }

    @Test
    fun p118_onlyARefusalSkipsTheBiometricCheck() {
        listOf("accept", "acceptForSession", "somethingNew").forEach { assertTrue(it, InboxApprovalOption(it, it).approves()) }
        listOf("decline", "cancel").forEach { assertFalse(it, InboxApprovalOption(it, it).approves()) }
    }

    @Test
    fun p118_openWorkerOpensTheChildThread() {
        val opened = ArrayList<String>()
        openWithChildApprovals(opened)
        tap("Open worker, Release worker")
        assertEquals(listOf("env-1/thr-child"), opened)
    }

    // ---- P2-78, P2-30, P2-29: channels, status lines, queue ----

    @Test
    fun p278_homeChannelsRowShowsStatusAndOpensChannels() {
        openRoute()
        openHome()
        shows("Channels")
        shows("1 connected")
        assertEquals("list_connections", sent("bot_channel").first().getJSONObject("request").getString("op"))
        tap("Channels")
        idle(60)
        shows("CHANNELS PAGE")
    }

    @Test
    fun p230_homeSaysWhenWorkWaitsAndStaysQuietWhenNothingDoes() {
        workRows.put(JSONObject().put("workKey", "w1").put("threadId", "thr-w1").put("title", "Nightly").put("state", "waiting_for_you").put("since", "2026-12-22T00:00:00Z"))
        openRoute()
        openHome()
        shows("1 waiting for your answer")
        emit(JSONObject().put("type", "bot_work_changed").put("subId", "cards-1").put("botId", "goat").put("rows", JSONArray()))
        idle(20)
        assertFalse("${texts()}", texts().any { "waiting for your answer" in it })
    }

    @Test
    fun p230_homeSaysWhenTheModelIsNotAvailable() {
        openHomeWithModel("gone-model", providerStatus = "ready")
        shows("Model unavailable: gone-model")
        shows("Choose another model")
    }

    @Test
    fun p230_aModelOfAProviderThatIsNotReadyIsUnavailable() {
        openHomeWithModel("gpt-5.4", providerStatus = "error")
        assertTrue("${texts()}", texts().any { it.startsWith("Model unavailable: ") })
    }

    @Test
    fun p230_aModelOfAReadyProviderIsNotMentioned() {
        openHomeWithModel("gpt-5.4", providerStatus = "ready")
        assertFalse("${texts()}", texts().any { it.startsWith("Model unavailable: ") })
    }

    private fun openHomeWithModel(model: String, providerStatus: String) {
        bot.put("defaultModelSelection", JSONObject().put("instanceId", "codex").put("model", model))
        connect()
        val probe = JSONObject().put("status", providerStatus).put("models", JSONArray().put(JSONObject().put("slug", "gpt-5.4").put("name", "GPT-5.4")))
        val codex = JSONObject().put("instanceId", "codex").put("driver", "codex").put("displayName", "Codex").put("probe", probe)
        emit(JSONObject().put("type", "providers").put("providers", JSONArray().put(codex)))
        openRoute()
        openHome()
    }

    private fun openWithPausedQueue() {
        lines.put(
            JSONObject().put("seq", 4).put("at", "2026-12-22T00:00:00Z").put("type", "checkpoint").put("fold", JSONObject()
                .put("queueRevision", 7).put("queuedInputs", JSONArray().put(JSONObject().put("inputId", "in-9").put("text", "Then ship it")))),
        )
        openRoute()
        hides("Waiting in the queue")
        waitForQueueRow()
    }

    private fun waitForQueueRow() {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while ("Waiting in the queue" !in texts() && System.nanoTime() < deadline) {
            // discipline-allow: test-fixed-sleep bounded poll: Compose runs the row's grace delay in real time
            Thread.sleep(50)
            idle(2)
        }
        shows("Waiting in the queue")
    }

    private fun threadLine(line: JSONObject) = emit(
        JSONObject().put("type", "thread_event").put("subId", "sub-bot").put("threadId", "thr-bot").put("line", line.put("at", "2026-12-22T00:01:00Z")),
    )

    @Test
    fun p229_messagesHeldInAPausedQueueCanBeSentNow() {
        openWithPausedQueue()
        tap("Send now")
        val resume = sent("resume_queue").single()
        assertEquals("thr-bot", resume.getString("threadId"))
        assertEquals(7L, resume.getLong("expectedQueueRevision"))
    }

    @Test
    fun p229_sendNowWorksAgainWhenTheRowLeftBeforeTheAnswer() {
        openWithPausedQueue()
        val answer = holdAnswer("resume_queue") { tap("Send now") }
        threadLine(JSONObject().put("seq", 5).put("type", "run.started").put("runId", "run-9").put("inputIds", JSONArray().put("in-9")))
        hides("Waiting in the queue")
        answer("{}")
        threadLine(JSONObject().put("seq", 6).put("type", "run.finished").put("runId", "run-9").put("outcome", "completed"))
        threadLine(JSONObject().put("seq", 7).put("type", "input.accepted").put("inputId", "in-10").put("text", "One more").put("mode", "followup"))
        waitForQueueRow()
        tap("Send now")
        assertEquals(2, sent("resume_queue").size)
    }

    @Test
    fun koreanCopyFollowsTheDeviceLanguage() {
        Locale.setDefault(Locale.KOREA)
        briefings.put(briefing())
        connect()
        emitPool(answering = "env-1")
        openRoute()
        shows("아침 브리핑")
        openHome()
        shows("주 기기")
        shows("채널")
    }

    @Test
    fun hostStatusFramesReachTheFrameBus() {
        val seen = ArrayList<String>()
        val stop = HostLiveFeatureFrameBus.register { env, frame -> if (frame.optString("type") == "host_status") seen.add(env) }
        connect()
        emitPool(answering = "env-1")
        stop()
        assertEquals(listOf("env-1"), seen)
    }
}
