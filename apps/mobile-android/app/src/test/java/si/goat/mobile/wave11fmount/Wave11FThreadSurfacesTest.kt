package si.goat.mobile.wave11fmount

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.R
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.find.ConversationFindEntry
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.features.threads.find.findConversationMatches
import si.goat.mobile.features.threads.find.initialFindIndex
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.voice.VoiceTranscriptCommit
import si.goat.mobile.features.voice.resolveVoiceTranscriptCommit
import si.goat.mobile.features.liveview.overlay.Wave11FBoardSummary
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.liveview.overlay.Wave11FHistoryHitAction
import si.goat.mobile.features.liveview.overlay.Wave11FPreviewChipKind
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.Wave11FThreadActionId
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.Wave11FVoiceDraftBinding
import si.goat.mobile.features.liveview.overlay.formatBrowserFloatSubtitle
import si.goat.mobile.features.liveview.overlay.resolveWave11FHistoryHitAction
import si.goat.mobile.features.liveview.overlay.wave11fBrowserFloatCards
import si.goat.mobile.features.liveview.overlay.wave11fBrowserPreviewLabel
import si.goat.mobile.features.liveview.overlay.wave11fDevicePreviewLabel
import si.goat.mobile.features.liveview.overlay.wave11fFindEntries
import si.goat.mobile.features.liveview.overlay.wave11fFindScrollIndex
import si.goat.mobile.features.liveview.overlay.wave11fPreviewChips
import si.goat.mobile.features.liveview.overlay.wave11fThreadActionItems
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Pure JVM behavior tests for N5-201 Wave 11F thread-screen surfaces:
 * preview chips (RN floating-working-control.tsx:237-241, device/browser-preview-button.tsx:15),
 * Thread actions menu and Board subtitle (RN ThreadHeader.tsx:55-76, lib/threadBoardEntry.ts:54-64),
 * Conversation Find entry ordering and reverseLayout scroll index mapping, floating browser card
 * visibility and formatting (RN ThreadBrowserFloat.tsx:60-100,118-140), history-hit routing, and
 * voice draft binding revision tracking.
 */
class Wave11FThreadSurfacesTest {

    private fun testStrings(id: Int): String = when (id) {
        R.string.w11f_mount_view_device -> "View device"
        R.string.w11f_mount_view_browser -> "View browser"
        R.string.w11f_mount_view_prefix -> "View"
        R.string.w11f_mount_devices_word -> "devices"
        R.string.w11f_mount_browser_tabs_words -> "browser tabs"
        R.string.w11f_mount_in_goat_browser -> "in GOAT browser"
        else -> error("Unexpected string id $id")
    }

    private fun sampleDevice(threadId: String, deviceId: String) = DevicePreview(
        hostId = "host-1",
        deviceId = deviceId,
        threadId = threadId,
        platform = DevicePlatform.ANDROID,
        physical = false,
        name = "Pixel",
    )

    private fun feedItem(
        id: String,
        kind: ThreadMessageKind,
        body: String,
    ) = ThreadFeedItem(
        id = id,
        kind = kind,
        authorLabel = kind.wireName,
        body = body,
        timestampLabel = "now",
    )

    // --- Preview chips labels and visibility ---

    @Test
    fun previewChipLabelsMatchRnSingularAndPluralCopy() {
        assertEquals("View device", wave11fDevicePreviewLabel(1).format(::testStrings))
        assertEquals("View 2 devices", wave11fDevicePreviewLabel(2).format(::testStrings))
        assertEquals("View 5 devices", wave11fDevicePreviewLabel(5).format(::testStrings))

        assertEquals("View browser", wave11fBrowserPreviewLabel(1).format(::testStrings))
        assertEquals("View 2 browser tabs", wave11fBrowserPreviewLabel(2).format(::testStrings))
        assertEquals("View 3 browser tabs", wave11fBrowserPreviewLabel(3).format(::testStrings))
    }

    @Test
    fun previewChipsFilterDevicesToThreadAndGateOnRouteAvailability() {
        val devices = listOf(
            sampleDevice(threadId = "thread-m3b", deviceId = "dev-1"),
            sampleDevice(threadId = "other-thread", deviceId = "dev-2"),
        )
        val tabs = listOf(
            Wave11FBrowserTab("tab-1", "mac-studio"),
            Wave11FBrowserTab("tab-2", "mac-studio"),
        )

        val both = wave11fPreviewChips(
            environmentId = "env-demo",
            threadId = "thread-m3b",
            devices = devices,
            browserTabs = tabs,
            canOpenDevicePreview = true,
            canOpenBrowserPreview = true,
        )
        assertEquals(2, both.size)
        assertEquals(Wave11FPreviewChipKind.DEVICE, both[0].kind)
        assertEquals("View device", both[0].label.format(::testStrings))
        assertEquals(
            GoatRoute.ThreadDevicePreview(GoatThreadRef("env-demo", "thread-m3b")),
            both[0].route,
        )
        assertEquals(Wave11FPreviewChipKind.BROWSER, both[1].kind)
        assertEquals("View 2 browser tabs", both[1].label.format(::testStrings))
        assertEquals(
            GoatRoute.ThreadBrowserPreview(GoatThreadRef("env-demo", "thread-m3b")),
            both[1].route,
        )

        // Gated off when routes cannot open.
        val deviceOnly = wave11fPreviewChips(
            environmentId = "env-demo",
            threadId = "thread-m3b",
            devices = devices,
            browserTabs = tabs,
            canOpenDevicePreview = true,
            canOpenBrowserPreview = false,
        )
        assertEquals(listOf(Wave11FPreviewChipKind.DEVICE), deviceOnly.map { it.kind })

        val noneWhenClosed = wave11fPreviewChips(
            environmentId = "env-demo",
            threadId = "thread-m3b",
            devices = devices,
            browserTabs = tabs,
            canOpenDevicePreview = false,
            canOpenBrowserPreview = false,
        )
        assertTrue(noneWhenClosed.isEmpty())

        // Hidden when counts are zero or environmentId is blank.
        val noneForOtherThread = wave11fPreviewChips(
            environmentId = "env-demo",
            threadId = "thread-empty",
            devices = devices,
            browserTabs = emptyList(),
            canOpenDevicePreview = true,
            canOpenBrowserPreview = true,
        )
        assertTrue(noneForOtherThread.isEmpty())

        val noneWhenEnvBlank = wave11fPreviewChips(
            environmentId = "  ",
            threadId = "thread-m3b",
            devices = devices,
            browserTabs = tabs,
            canOpenDevicePreview = true,
            canOpenBrowserPreview = true,
        )
        assertTrue(noneWhenEnvBlank.isEmpty())
    }

    // --- Thread actions menu items and Board subtitle ---

    @Test
    fun threadActionsMenuAlwaysIncludesFindAndShowsBoardOnlyWhenAvailable() {
        val withoutBoard = wave11fThreadActionItems(boardSummary = null)
        assertEquals(listOf(Wave11FThreadActionId.FIND_IN_THREAD), withoutBoard.map { it.id })
        assertEquals(Wave11FText.Res(R.string.w11f_find_in_thread), withoutBoard.single().title)
        assertTrue(withoutBoard.single().subtitleParts.isEmpty())

        val withQuietBoard = wave11fThreadActionItems(Wave11FBoardSummary(needsYou = 0, active = 0))
        assertEquals(
            listOf(Wave11FThreadActionId.BOARD, Wave11FThreadActionId.FIND_IN_THREAD),
            withQuietBoard.map { it.id },
        )
        assertEquals(Wave11FText.Res(R.string.w11f_board_title), withQuietBoard[0].title)
        assertTrue(withQuietBoard[0].subtitleParts.isEmpty())

        val withNeedsAndActive = wave11fThreadActionItems(Wave11FBoardSummary(needsYou = 2, active = 3))
        assertEquals(
            listOf(
                Wave11FText.Res(R.string.w11f_board_need_you_count, 2),
                Wave11FText.Res(R.string.w11f_board_active_count, 3),
            ),
            withNeedsAndActive[0].subtitleParts,
        )

        val activeOnly = wave11fThreadActionItems(Wave11FBoardSummary(needsYou = 0, active = 1))
        assertEquals(
            listOf(Wave11FText.Res(R.string.w11f_board_active_count, 1)),
            activeOnly[0].subtitleParts,
        )
    }

    // --- Find entries ordering and reverseLayout reveal index mapping ---

    @Test
    fun findEntriesAreChronologicalUserAndAssistantNonEmptyAndRevealMapsBackToReverseLayoutIndex() {
        // ThreadDetailScreen's LazyColumn(reverseLayout = true) receives newest-first items.
        val itemsNewestFirst = listOf(
            feedItem("m-newest", ThreadMessageKind.ASSISTANT, "Latest deploy succeeded."),
            feedItem("tool-1", ThreadMessageKind.TOOL, "deploy script output"),
            feedItem("m-empty", ThreadMessageKind.ASSISTANT, ""),
            feedItem("m-mid", ThreadMessageKind.USER, "Check the deploy status"),
            feedItem("sys-1", ThreadMessageKind.SYSTEM, "deploy system note"),
            feedItem("m-oldest", ThreadMessageKind.USER, "Start deploy"),
        )

        val entries = wave11fFindEntries(itemsNewestFirst)
        assertEquals(
            listOf(
                ConversationFindEntry("m-oldest", "Start deploy"),
                ConversationFindEntry("m-mid", "Check the deploy status"),
                ConversationFindEntry("m-newest", "Latest deploy succeeded."),
            ),
            entries,
        )

        // ConversationFindModels picks the newest match (lastIndex) when entries are chronological.
        val matches = findConversationMatches(entries, "deploy")
        assertEquals(listOf("m-oldest", "m-mid", "m-newest"), matches.map { it.entryId })
        val newestMatch = matches[initialFindIndex(matches, startEntryId = null)]
        assertEquals("m-newest", newestMatch.entryId)

        // Reveal index maps back to itemsNewestFirst for LazyListState.animateScrollToItem.
        assertEquals(0, wave11fFindScrollIndex(itemsNewestFirst, "m-newest"))
        assertEquals(3, wave11fFindScrollIndex(itemsNewestFirst, "m-mid"))
        assertEquals(5, wave11fFindScrollIndex(itemsNewestFirst, "m-oldest"))
        assertEquals(-1, wave11fFindScrollIndex(itemsNewestFirst, "tool-1"))
        assertEquals(-1, wave11fFindScrollIndex(itemsNewestFirst, "missing"))
    }

    @Test
    fun findScrollIndexPrefersMessageItemWhenIdCollidesWithToolItem() {
        val itemsNewestFirst = listOf(
            feedItem("dup-1", ThreadMessageKind.TOOL, "tool payload"),
            feedItem("dup-1", ThreadMessageKind.ASSISTANT, "assistant reply"),
        )
        assertEquals(1, wave11fFindScrollIndex(itemsNewestFirst, "dup-1"))
    }

    // --- Floating browser card visibility and formatting ---

    @Test
    fun browserFloatCardsHideWithoutTabsOrRouteAndTargetEachTab() {
        val tabs = listOf(
            Wave11FBrowserTab(tabId = "tab-1", machine = "mac-studio"),
            Wave11FBrowserTab(tabId = "tab-2", machine = "   "),
            Wave11FBrowserTab(tabId = "tab-3", machine = null),
        )

        val cards = wave11fBrowserFloatCards(
            environmentId = "env-demo",
            threadId = "thread-m3b",
            tabs = tabs,
            canOpenBrowserPreview = true,
        )
        assertEquals(3, cards.size)
        assertEquals("tab-1", cards[0].tabId)
        assertEquals("mac-studio", cards[0].machine)
        assertEquals(
            GoatRoute.ThreadBrowserPreview(GoatThreadRef("env-demo", "thread-m3b"), tabId = "tab-1"),
            cards[0].route,
        )
        assertNull(cards[1].machine)
        assertNull(cards[2].machine)
        assertEquals("in GOAT browser · mac-studio", formatBrowserFloatSubtitle("in GOAT browser", cards[0].machine))
        assertEquals("in GOAT browser", formatBrowserFloatSubtitle("in GOAT browser", cards[1].machine))

        assertTrue(
            wave11fBrowserFloatCards("env-demo", "thread-m3b", emptyList(), canOpenBrowserPreview = true).isEmpty(),
        )
        assertTrue(
            wave11fBrowserFloatCards("env-demo", "thread-m3b", tabs, canOpenBrowserPreview = false).isEmpty(),
        )
        assertTrue(
            wave11fBrowserFloatCards("", "thread-m3b", tabs, canOpenBrowserPreview = true).isEmpty(),
        )
    }

    // --- History hit routing ---

    @Test
    fun historyHitJumpsInCurrentThreadOrOpensOtherThreadWhenDrawable() {
        val items = listOf(
            feedItem("m-2", ThreadMessageKind.ASSISTANT, "second"),
            feedItem("m-1", ThreadMessageKind.USER, "first"),
        )

        val sameThreadHit = HistorySearchHit(
            threadId = "thread-m3b",
            title = "Current",
            source = HistoryHitSource.USER,
            snippet = "first",
            messageId = "m-1",
        )
        assertEquals(
            Wave11FHistoryHitAction.JumpInThread(1),
            resolveWave11FHistoryHitAction("env-demo", "thread-m3b", items, sameThreadHit) { true },
        )

        val otherThreadHit = HistorySearchHit(
            threadId = "thread-other",
            title = "Other",
            source = HistoryHitSource.ASSISTANT,
            snippet = "match",
            messageId = "m-9",
        )
        val expectedRoute = GoatRoute.Thread(
            GoatThreadTarget.Existing(GoatThreadRef("env-demo", "thread-other")),
        )
        assertEquals(
            Wave11FHistoryHitAction.OpenThread(expectedRoute),
            resolveWave11FHistoryHitAction("env-demo", "thread-m3b", items, otherThreadHit) { true },
        )
        assertEquals(
            Wave11FHistoryHitAction.None,
            resolveWave11FHistoryHitAction("env-demo", "thread-m3b", items, otherThreadHit) { false },
        )
    }

    // --- Voice draft binding and surfaces state ---

    @Test
    fun voiceDraftBindingTracksRevisionsAndCommitsIntoDraftCallback() {
        var draft = "Hello"
        val binding = Wave11FVoiceDraftBinding("thread:thread-m3b")
        binding.sync(draft) { draft = it }

        val captured = binding.capture()
        // Re-syncing identical text must not invalidate an in-flight dictation revision.
        binding.sync("Hello") { draft = it }
        val commit = resolveVoiceTranscriptCommit(
            captured = captured,
            current = binding.capture(),
            transcript = "world",
            locale = "en-US",
        )
        assertTrue(commit is VoiceTranscriptCommit.Committed)
        val committed = commit as VoiceTranscriptCommit.Committed
        binding.commit(committed.text, committed.caret)
        assertEquals("Hello world", draft)

        // Editing draft externally while recording marks capture stale.
        val capturedBeforeEdit = binding.capture()
        binding.sync("Hello world edited") { draft = it }
        val stale = resolveVoiceTranscriptCommit(
            captured = capturedBeforeEdit,
            current = binding.capture(),
            transcript = "late",
            locale = "en-US",
        )
        assertEquals(VoiceTranscriptCommit.Stale, stale)
    }

    @Test
    fun surfacesStateTracksFindAndBoardOpenLifecycle() {
        val surfaces = Wave11FThreadSurfaces(
            services = Wave11FServices.None,
            environmentId = "env-demo",
            threadId = "thread-m3b",
        )
        assertFalse(surfaces.isFindOpen)
        assertFalse(surfaces.isBoardOpen)
        assertEquals(0, surfaces.findOpenId)

        surfaces.openFind()
        assertTrue(surfaces.isFindOpen)
        assertEquals(1, surfaces.findOpenId)

        surfaces.updateFindQuery("deploy")
        assertEquals("deploy", surfaces.findQuery)

        surfaces.openFind(query = "history", startEntryId = "m-1")
        assertEquals(2, surfaces.findOpenId)
        assertEquals("history", surfaces.findQuery)
        assertEquals("m-1", surfaces.findStartEntryId)

        surfaces.closeFind()
        assertFalse(surfaces.isFindOpen)

        surfaces.openBoard()
        assertTrue(surfaces.isBoardOpen)
        surfaces.closeBoard()
        assertFalse(surfaces.isBoardOpen)
    }
}
