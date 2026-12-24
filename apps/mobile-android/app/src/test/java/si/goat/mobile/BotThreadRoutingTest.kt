package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HeldThreadRef
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.chat.botChatOpener
import si.goat.mobile.features.inbox.openInboxThread
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.openInAppMarkdownLink
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCardVia
import si.goat.mobile.features.threads.detail.crossThreadOpen
import si.goat.mobile.features.threads.detail.navigateBackToMainThread
import si.goat.mobile.features.threads.detail.resolveTurnThreadCardPresentation
import si.goat.mobile.features.threads.detail.threadLinkOpener
import si.goat.mobile.features.threads.list.openThreadViaNavigatorOrCallback
import si.goat.mobile.navigation.BotChatRequest
import si.goat.mobile.navigation.BotChatTarget
import si.goat.mobile.navigation.DecisionTargetRoute
import si.goat.mobile.navigation.GoatDecisionTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.botChatOf
import si.goat.mobile.navigation.open
import si.goat.mobile.navigation.placeThread

/** A thread that is a bot's own chat opens as that bot's chat, wherever it is opened from. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotThreadRoutingTest {
    private var workspace = workspace()
    private var metadata = mapOf(
        meta("env-hub", "thr_new", isBotSession = true),
        meta("env-hub", "thr_channel", isBotSession = true),
        meta("env-hub", "thr_closed", isBotSession = true),
        meta("env-hub", "thr_worker"),
        meta("env-hub", "thr_side", sideChatOf = "thr_goat"),
    )

    // ---- Which threads are a bot's own chat ----

    @Test
    fun aBotsSessionItsTabsAndItsCardsAreItsChat() {
        assertEquals("main", botOf("thr_goat"))
        assertEquals("main", botOf("thr_tab"))
        assertEquals("A chat the bot's list does not have yet", "main", botOf("thr_new"))
        assertEquals("ops", botOf("thr_ops"))
        assertEquals(BotChatTarget("main", "env-hub", "thr_tab", isMain = true), botChatOf(GoatThreadRef("env-hub", "thr_tab"), workspace, metadata))
    }

    @Test
    fun aThreadABotStartedAndASideChatAreNot() {
        assertNull("The bot only started it", botOf("thr_worker"))
        assertNull("A worker's card can carry the bot's id", botOf("thr_tagged"))
        assertNull("A side chat is a thread of its own", botOf("thr_side"))
        assertNull(botOf("thr_plain"))
        assertNull(botOf("thr_unknown"))
    }

    @Test
    fun aConversationBotChatCannotShowStaysAThread() {
        assertNull("A channel's conversation hangs under the bot's session", botOf("thr_channel"))
        assertNull("A chat that was closed", botOf("thr_closed"))
        for (id in listOf("thr_channel", "thr_closed")) {
            val shown = card(id)
            assertEquals("It is still named after its bot", "main", shown.bot?.botId)
            val nav = navigator(thread("thr_plain"))
            requireNotNull(crossThreadOpen(shown.bot!!, shown.openTargetId, botChatOpener(nav), null)).invoke()
            assertEquals(listOf(thread("thr_plain"), thread(id)), nav.routes())
            assertNull(nav.state.botChatRequest)
        }
    }

    @Test
    fun aBotIsOnlyFoundOnItsOwnComputer() {
        assertNull("The same thread id on another computer", botOf("thr_goat", "env-far"))
        assertNull("No computer is named", botChatOf(GoatThreadRef("", "thr_goat"), twoComputers(), metadata))
        assertNull("This bot is gone, though its card stays", botOf("thr_old"))
    }

    @Test
    fun aComputerCanBeNamedByItsPenNodeId() {
        assertEquals("env-hub", botChatOf(GoatThreadRef("node-hub", "thr_goat"), workspace, metadata)?.environmentId)
        assertEquals("env-hub", botChatOf(GoatThreadRef("env-far", encodeRemoteMachineThreadId("node-hub", "thr_goat")), workspace, metadata)?.environmentId)
        assertNull(botChatOf(GoatThreadRef("node-other", "thr_goat"), workspace, metadata))
    }

    @Test
    fun aComputerThatIsAwayStillOpensItsBotsChatFromTheCard() {
        workspace = workspace.copy(bots = emptyList(), hosts = workspace.hosts.map { it.copy(isOnline = false) })
        assertEquals("main", botOf("thr_new"))
        assertNull(botOf("thr_channel"))
        assertNull(botOf("thr_worker"))
        workspace = workspace.copy(hosts = workspace.hosts.map { it.copy(isOnline = true) })
        assertNull("Its bots are still on the way", botOf("thr_new"))
    }

    @Test
    fun anIdOnTwoComputersNeedsOneNamed() {
        val two = twoComputers()
        assertNull(placeThread("thr_goat", two))
        assertEquals(GoatThreadRef("env-hub", "thr_goat"), placeThread("thr_goat", two, nearEnvironmentId = "env-hub"))
        assertNull(placeThread("thr_goat", two, nearEnvironmentId = "env-third"))
        assertEquals(GoatThreadRef("env-far", "thr_goat"), placeThread("env-far::thr_goat", two))
        assertEquals(GoatThreadRef("env-hub", "thr_plain"), placeThread("thr_plain", two))
        assertEquals("An id nobody holds belongs to the page that names it", GoatThreadRef("env-hub", "thr_nowhere"), placeThread("thr_nowhere", two, "env-hub"))
    }

    // ---- From a list, a link or a notification ----

    @Test
    fun theThreadsListInboxAndDecisionsOpenBotChat() {
        val opened = listOf<GoatNavigator.() -> Unit>(
            { openThreadViaNavigatorOrCallback(this, "env-hub", "thr_goat") { error("no fallback") } },
            { openInboxThread("env-hub", "thr_goat") },
            { selectDetail(requireNotNull(GoatDecisionTarget(threadId = "thr_goat", environmentId = "env-hub").originRoute)) },
            { open("goat2://threads/env-hub/thr_goat") },
        )
        for (open in opened) {
            val nav = navigator().apply(open)
            assertEquals(listOf(goat), nav.routes())
            assertEquals(WorkspaceTab.BOTS, nav.selectedTab)
            assertEquals("thr_goat", nav.state.botChatRequest?.target?.threadId)
        }
    }

    @Test
    fun aTabOpensItsBotOnThatTab() {
        val nav = navigator()
        openThreadViaNavigatorOrCallback(nav, "env-hub", "thr_tab") { error("no fallback") }
        assertEquals(listOf(goat), nav.routes())
        assertEquals("thr_tab", nav.state.botChatRequest?.target?.threadId)
    }

    @Test
    fun aWorkerOfABotStillOpensAsAThread() {
        val nav = navigator()
        openThreadViaNavigatorOrCallback(nav, "env-hub", "thr_worker") { error("no fallback") }
        assertEquals(listOf(thread("thr_worker")), nav.routes())
        assertEquals(WorkspaceTab.THREADS, nav.selectedTab)
        assertNull(nav.state.botChatRequest)
    }

    @Test
    fun withoutABotChatScreenTheThreadOpens() {
        val nav = navigator(names = arrayOf(GoatRouteName.Thread))
        openThreadViaNavigatorOrCallback(nav, "env-hub", "thr_goat") { error("no fallback") }
        assertEquals(listOf(thread("thr_goat")), nav.routes())
    }

    @Test
    fun aLinksPromptGoesAlong() {
        val nav = navigator()
        assertTrue(nav.open("goat2://threads/env-hub/thr_goat?prompt=Ship%20it"))
        assertEquals(BotChatRequest(BotChatTarget("main", "env-hub", "thr_goat", isMain = true), "Ship it"), nav.state.botChatRequest)
    }

    @Test
    fun aLinkThatCameBeforeTheBotsFollowsThem() {
        val known = workspace
        workspace = known.copy(bots = emptyList(), threads = emptyList())
        val nav = navigator()
        assertTrue(nav.open("goat2://threads/env-hub/thr_goat"))
        assertEquals(listOf(thread("thr_goat")), nav.routes())
        assertEquals(GoatThreadRef("env-hub", "thr_goat"), nav.linkedThread)
        nav.followBotChat()
        assertEquals("Nothing is known yet", listOf(thread("thr_goat")), nav.routes())
        workspace = known
        nav.followBotChat()
        assertEquals(listOf(goat), nav.routes())
        assertEquals(WorkspaceTab.BOTS, nav.selectedTab)
        assertNull(nav.linkedThread)
    }

    @Test
    fun aLinkedThreadThePersonLeftOrCoveredStays() {
        val known = workspace
        workspace = known.copy(bots = emptyList(), threads = emptyList())
        val nav = navigator()
        nav.open("goat2://threads/env-hub/thr_goat")
        nav.push(thread("thr_plain"))
        workspace = known
        nav.followBotChat()
        assertEquals(listOf(thread("thr_goat"), thread("thr_plain")), nav.routes())
        nav.selectDetail(thread("thr_worker"))
        assertNull(nav.linkedThread)
    }

    // ---- From inside another page ----

    @Test
    fun fromAThreadTheChatOpensOverItAndBackReturns() {
        val opened = listOf<GoatNavigator.() -> Unit>(
            { requireNotNull(threadLinkOpener(this, "env-hub") { workspace }).invoke("thr_goat") },
            { requireNotNull(botChatOpener(this)).invoke(requireNotNull(card("thr_goat").bot)) },
            { assertTrue(openInAppMarkdownLink(this, scope(), "goat-thread://v1/thr_goat") { error("not unavailable") }) },
            { assertTrue(openInAppMarkdownLink(this, scope(), "goat2://threads/env-hub/thr_goat") { error("not unavailable") }) },
            { navigate(thread("thr_goat")) },
            { openLinkedThread(thread("thr_goat")) },
        )
        for (open in opened) {
            val nav = navigator(thread("thr_plain")).apply(open)
            assertEquals(listOf(thread("thr_plain"), goat), nav.routes())
            assertEquals("thr_goat", nav.state.botChatRequest?.target?.threadId)
            nav.open()
            assertEquals("Opened twice", listOf(thread("thr_plain"), goat), nav.routes())
            nav.goBack()
            assertEquals(listOf(thread("thr_plain")), nav.routes())
        }
    }

    @Test
    fun aChatDirectlyBelowIsReturnedTo() {
        val nav = navigator(goat, thread("thr_worker"))
        requireNotNull(threadLinkOpener(nav, "env-hub") { workspace }).invoke("thr_tab")
        assertEquals(listOf(goat), nav.routes())
        assertEquals("thr_tab", nav.state.botChatRequest?.target?.threadId)

        val main = navigator(GoatRoute.GoatBot(null, "env-hub"), thread("thr_worker"))
        main.push(thread("thr_goat"))
        assertEquals("GOAT's chat opened without its id", listOf<GoatRoute>(GoatRoute.GoatBot(null, "env-hub")), main.routes())
        val bare = navigator(GoatRoute.GoatBot())
        bare.push(thread("thr_goat"))
        assertEquals("It may be the GOAT of another computer", listOf(GoatRoute.GoatBot(), goat), bare.routes())

        val other = navigator(GoatRoute.GoatBot("ops", "env-hub"), thread("thr_worker"))
        other.push(thread("thr_goat"))
        assertEquals(listOf(GoatRoute.GoatBot("ops", "env-hub"), thread("thr_worker"), goat), other.routes())
    }

    @Test
    fun aWorkersWayBackToItsBotIsTheBotsChat() {
        val opened = navigator(goat, thread("thr_worker"))
        navigateBackToMainThread(opened, GoatThreadRef("env-hub", "thr_goat"))
        assertEquals(listOf(goat), opened.routes())

        val listed = navigator(thread("thr_worker"))
        navigateBackToMainThread(listed, GoatThreadRef("env-hub", "thr_goat"))
        assertEquals(listOf(goat), listed.routes())
    }

    @Test
    fun aSecondNavigatorOverTheSameStackOpensBotChatToo() {
        val nav = navigator(thread("thr_plain"))
        GoatNavigator(nav.state, nav.registry).push(thread("thr_goat"))
        assertEquals(listOf(thread("thr_plain"), goat), nav.routes())
    }

    @Test
    fun aPlainThreadLinkStillSelectsItsThread() {
        val nav = navigator(thread("thr_worker"))
        assertTrue(openInAppMarkdownLink(nav, scope(), "goat-thread://v1/thr_plain") { error("not unavailable") })
        assertEquals(listOf(thread("thr_plain")), nav.routes())
    }

    @Test
    fun aLinkToAnIdOnTwoComputersOpensNothing() {
        workspace = twoComputers()
        val nav = navigator(thread("thr_x", "env-third"))
        requireNotNull(threadLinkOpener(nav, "env-third") { workspace }).invoke("thr_goat")
        assertEquals(listOf(thread("thr_x", "env-third")), nav.routes())
        requireNotNull(threadLinkOpener(nav, "env-hub") { workspace }).invoke("thr_goat")
        assertEquals("The page's own computer has it", goat, nav.topRoute)
    }

    // ---- The "Sent to GOAT" card ----

    @Test
    fun aCardThatNamesTheComputerByItsPenNodeIdOpensTheBotsChat() {
        for (machine in listOf("env-hub", "node-hub", "pen-hub")) {
            val shown = card("thr_tab", machine)
            assertEquals(machine, "main", shown.bot?.botId)
            assertEquals(machine, "env-hub", shown.bot?.environmentId)
            val nav = navigator(thread("thr_x", "env-far"))
            requireNotNull(crossThreadOpen(shown.bot!!, shown.openTargetId, botChatOpener(nav), null)).invoke()
            assertEquals(machine, goat, nav.topRoute)
            assertEquals(machine, "thr_tab", nav.state.botChatRequest?.target?.threadId)
        }
        assertNull("A computer this phone does not know", card("thr_goat", "node-other").bot)
    }

    @Test
    fun aCardWithOnlyTheComputersRecordOpensTheBotsChatFromItsThread() {
        val recorded = TurnThreadCardTarget("thr_new", via = TurnThreadCardVia.SEND, nodeId = "pen-hub", targetBotId = "main", targetBotName = "GOAT", targetIsBot = true)
        val shown = resolveTurnThreadCardPresentation(recorded, workspace, emptyMap(), "env-far")
        assertNull("The record names no computer this phone can open", shown.bot?.environmentId)
        val nav = navigator(thread("thr_x", "env-far"))
        requireNotNull(crossThreadOpen(shown.bot!!, shown.openTargetId, botChatOpener(nav), threadLinkOpener(nav, "env-far") { workspace })).invoke()
        assertEquals(goat, nav.topRoute)
    }

    // ---- Fixtures ----

    private val goat = GoatRoute.GoatBot("main", "env-hub")

    private fun botOf(id: String, environmentId: String = "env-hub") = botChatOf(GoatThreadRef(environmentId, id), workspace, metadata)?.botId

    private fun card(id: String, machine: String? = null) = resolveTurnThreadCardPresentation(
        TurnThreadCardTarget(id, via = TurnThreadCardVia.SEND, nodeId = machine), workspace, metadata, if (machine == null) "env-hub" else "env-far",
    )

    private fun thread(id: String, environmentId: String = "env-hub") = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, id)))

    private fun GoatNavigator.routes(): List<GoatRoute> = stack.map { it.route }

    private fun navigator(
        vararg routes: GoatRoute,
        names: Array<GoatRouteName> = arrayOf(GoatRouteName.Thread, GoatRouteName.GoatBot, GoatRouteName.Decisions),
    ): GoatNavigator {
        val registry = GoatDestinationRegistry().apply { names.forEach { name -> register(name) {} } }
        val nav = GoatNavigator(GoatNavigationState(), registry)
        nav.state.setStack(routes.map(nav.state::entry))
        nav.state.botChatOf = { botChatOf(it, workspace, metadata) }
        return nav
    }

    private fun scope(): RichContentScope {
        val host = object : GoatRichContentHost {
            override fun heldThreadRefs() = listOf(HeldThreadRef("env-hub", "thr_goat"), HeldThreadRef("env-hub", "thr_plain"))
        }
        return RichContentScope(host = host, environmentId = "env-hub", threadId = "thr_plain", machineLabel = "Hub")
    }

    private fun twoComputers() = workspace().let { one ->
        one.copy(
            threads = one.threads + summary("thr_goat", "env-far"),
            bots = one.bots + bot("main", "GOAT", "thr_goat", environmentId = "env-far", isMain = true),
        )
    }

    private fun workspace() = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "J", needsYouCount = 0,
        bots = listOf(bot("main", "GOAT", "thr_goat", tabs = listOf("thr_tab"), isMain = true).copy(closedChatThreadIds = listOf("thr_closed")), bot("ops", "Ops", "thr_ops")),
        threads = listOf(
            summary("thr_goat", botId = "main"),
            summary("thr_new", botId = "main"),
            summary("thr_channel", botId = "main", parent = "env-hub::thr_goat"),
            summary("thr_closed", botId = "main"),
            summary("thr_old", botId = "gone"),
            summary("thr_worker", parent = "thr_goat"),
            summary("thr_tagged", botId = "main", parent = "thr_goat"),
            summary("thr_side", botId = "main"),
            summary("thr_plain"),
        ),
        inboxItems = emptyList(), librarySections = emptyList(),
        hosts = listOf(host("env-hub", "node-hub", "pen-hub"), host("env-far", "node-far")),
    )

    private fun host(id: String, vararg nodeIds: String) = HostConnectionSummary(
        id, id, ConnectionRouteKind.PEN_RELAY, "", isActive = id == "env-hub", isOnline = true, nodeIds = nodeIds.toSet(),
    )

    private fun summary(id: String, environmentId: String = "env-hub", botId: String? = null, parent: String? = null) = ThreadSummary(
        "$environmentId::$id", id, "", "", "", environmentId = environmentId, botId = botId, parentThreadId = parent,
    )

    private fun meta(environmentId: String, id: String, isBotSession: Boolean = false, sideChatOf: String? = null) =
        "$environmentId::$id" to ThreadListItemMetadata(
            "$environmentId::$id", environmentId, isBotSession = isBotSession || sideChatOf != null, sideChatOfThreadId = sideChatOf, isSideChat = sideChatOf != null,
        )

    private fun bot(id: String, name: String, session: String, environmentId: String = "env-hub", tabs: List<String> = emptyList(), isMain: Boolean = false) =
        BotSummary(id, name, "Hub", BotRunStatus.IDLE, "", 0, rosterEnvironmentId = environmentId, sessionThreadId = session, isMain = isMain, chatThreadIds = tabs)
}
