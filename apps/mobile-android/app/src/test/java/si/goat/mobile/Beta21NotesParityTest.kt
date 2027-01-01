// discipline-allow: test-bloat-ratio A note sent twice that conflicts with its own words, whose production file is in features/notes/.
package si.goat.mobile

import android.app.Application
import android.graphics.Bitmap
import android.os.Looper
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.lifecycle.Lifecycle
import java.io.ByteArrayOutputStream
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.media.MediaBinaryPayload
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.notes.*
import si.goat.mobile.features.richcontent.media.LocalMediaDecodeDispatcher
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.LocalUnsavedForms
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.open
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.testsupport.findComposeRoots

/**
 * Android Beta .21 lane A13: automatic note outbox flush (P1-23), inline note images (P2-91) and formatted live
 * editing (P2-48). The screen tests drive the real [NoteDestination] against a scripted host.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
// A plain Application: the real one preloads preferences on a thread that can outlive a test.
@Config(sdk = [34], application = Application::class)
class Beta21NotesParityTest {

    @After
    fun drainMainLooper() {
        UnifiedMediaCache.clearAll()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    // --- P1-23: offline drafts flush by themselves ---
    @Test
    fun p123_pendingDraftFlushesWhenTheHostReconnectsWithoutManualRefresh() {
        val host = ScriptedNotesHost(online = false)
        host.seedDraft("plan.md", "# Written offline")
        withNoteScreen(host, "plan.md") { screen ->
            assertTrue("Nothing may be sent while offline", host.writes.isEmpty())

            host.setOnline(true)
            screen.pump()

            assertEquals("The draft must reach the hub on reconnect", listOf("# Written offline"), host.writes.map { it.body })
            assertEquals("The delivered draft must leave the outbox", 0, host.draftCount())
        }
    }

    @Test
    fun p123_pendingDraftFlushesWhenTheAppResumes() {
        val host = ScriptedNotesHost(online = true)
        withNoteScreen(host, "other.md") { screen ->
            screen.controller.pause()
            screen.pump()
            runBlocking {
                NotesOutboxRegistry.controllerFor(host)
                    .enqueue(NoteEdit(ENV, "plan.md", "# Stuck draft", NoteStatus.IDEA, null, 10L))
            }
            assertTrue(host.writes.isEmpty())

            screen.controller.resume()
            screen.pump()

            assertEquals(listOf("# Stuck draft"), host.writes.map { it.body })
        }
    }

    @Test
    fun p123_flushTargetsAreOnlyHostsThatCanTakeAWriteNow() {
        val base = snapshot(online = true)
        val host = base.hosts.single()
        val hosts = listOf(host.copy(id = "z"), host.copy(id = "off", isOnline = false), host.copy(id = "expired", authExpired = true), host.copy(id = "a"))
        assertEquals(listOf("a", "z"), notesFlushTargets(base.copy(hosts = hosts)))
        assertEquals("The flag describes the active host only", listOf("a", "z"), notesFlushTargets(base.copy(hosts = hosts, isOffline = true)))
    }

    @Test
    fun p123_editingADraftThatFlushesMeanwhileDoesNotConflictWithItself() {
        val host = ScriptedNotesHost(online = false)
        host.seedDraft("plan.md", "# Written offline")
        withNoteScreen(host, "plan.md") { screen ->
            screen.click("Edit markdown")
            host.setOnline(true)
            screen.pump()
            assertEquals(listOf<String?>(null), host.writes.map { it.baseRevision })

            screen.editor()!!.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("Written offline, then more"))
            screen.pump()
            screen.click("Save on phone")
            assertEquals("# Written offline, then more", host.writes.last().body)
            assertEquals(document("plan.md", "# Written offline").revision, host.writes.last().baseRevision)
        }
    }

    @Test
    fun aLinkDoesNotCancelTheWriteOfANote() {
        val host = ScriptedNotesHost(online = true)
        host.notes["plan.md"] = "Before"
        withNoteScreen(host, "plan.md") { screen ->
            screen.click("Edit markdown")
            screen.editor()!!.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("After"))
            screen.pump()
            val gate = host.holdWrites()
            screen.click("Save on phone")
            assertEquals(listOf("After"), host.writes.map { it.body })

            assertTrue(screen.navigator.open(GoatDeepLink.Tab(WorkspaceTab.INBOX)))
            screen.pump()
            screen.click("Discard")
            assertFalse("The note stays while it is saving", screen.navigator.state.selectedTab == WorkspaceTab.INBOX)

            gate.complete(Unit)
            screen.pump()
            assertEquals("Sent once", 1, host.writes.size)
            assertEquals("The delivered draft leaves the outbox", 0, host.draftCount())
            assertTrue(screen.navigator.open(GoatDeepLink.Tab(WorkspaceTab.INBOX)))
            assertEquals("A saved note does not ask", WorkspaceTab.INBOX, screen.navigator.state.selectedTab)
        }
    }

    @Test
    fun p123_editsSavedDuringAWriteStillContinueFromTheLastDeliveredText() = runTest {
        val host = ScriptedNotesHost(online = true)
        val controller = NotesOutboxRegistry.controllerFor(host)
        val gate = host.holdWrites()
        fun edit(body: String, at: Long) = NoteEdit(ENV, "a.md", body, NoteStatus.IDEA, "r1", at)
        controller.enqueue(edit("one", 1L))
        val flush = launch { flushNotesOutbox(host, ENV) { true } }
        runCurrent()
        controller.enqueue(edit("two", 2L))
        gate.complete(Unit)
        flush.join()
        assertEquals(listOf("r1", document("a.md", "one").revision), host.writes.map { it.baseRevision })
        val base = controller.enqueue(edit("three", 3L), NoteSavedSnapshot("two", NoteStatus.IDEA))
        assertEquals("The editor still holds r1", document("a.md", "two").revision, base)
        controller.discard(ENV, "a.md", 3L)
        assertEquals("Other text never adopts a newer revision", "r1", controller.enqueue(edit("x", 4L), NoteSavedSnapshot("other", NoteStatus.IDEA)))
    }

    @Test
    fun p123_aSaveThatJoinsAFlushWhoseOwnerLeftIsStillDelivered() = runTest {
        val host = ScriptedNotesHost(online = true)
        val controller = NotesOutboxRegistry.controllerFor(host)
        val gate = host.holdWrites()
        var ownerActive = true
        controller.enqueue(NoteEdit(ENV, "a.md", "one", NoteStatus.IDEA, null, 1L))
        val owner = launch { flushNotesOutbox(host, ENV) { ownerActive } }
        runCurrent()
        ownerActive = false
        controller.enqueue(NoteEdit(ENV, "b.md", "two", NoteStatus.IDEA, null, 2L))
        val joined = launch { flushNotesOutbox(host, ENV) { true } }
        runCurrent()
        gate.complete(Unit)
        owner.join()
        joined.join()
        assertEquals(listOf("a.md", "b.md"), host.writes.map { it.path })
    }

    @Test
    fun p123_draftIsTriedAgainWhenWriteAccessArrivesAfterTheConnection() = runTest {
        val host = ScriptedNotesHost(online = true).apply { canWrite = false }
        host.seedDraft("plan.md", "# Late access")
        val worker = launch { NotesOutboxWorker(host, listOf(1_000L, 1_000L)).run(MutableStateFlow(Lifecycle.State.RESUMED)) }
        runCurrent()
        assertTrue("No write without access", host.writes.isEmpty())

        host.canWrite = true
        advanceTimeBy(1_001L)
        runCurrent()
        assertEquals(listOf("# Late access"), host.writes.map { it.body })
        worker.cancelAndJoin()
    }

    @Test
    fun p123_failingWritesStopAfterTheRetriesAndStartAgainOnResume() = runTest {
        val host = ScriptedNotesHost(online = true)
        host.onWrite = { CoreValueResult.Failure("Request timed out.") }
        host.seedDraft("plan.md", "# Draft")
        val states = MutableStateFlow(Lifecycle.State.RESUMED)
        val worker = launch { NotesOutboxWorker(host, listOf(1_000L, 1_000L)).run(states) }
        advanceTimeBy(60_000L)
        assertEquals("One try and two retries", 3, host.writes.size)
        assertEquals("A failed draft stays on the phone", 1, host.draftCount())

        states.value = Lifecycle.State.STARTED
        advanceTimeBy(60_000L)
        assertEquals("Losing focus alone sends nothing", 3, host.writes.size)
        host.onWrite = null
        states.value = Lifecycle.State.RESUMED
        runCurrent()
        assertEquals(4, host.writes.size)
        assertEquals(0, host.draftCount())
        worker.cancelAndJoin()
    }

    @Test
    fun p123_nothingIsSentFromTheBackground() = runTest {
        val host = ScriptedNotesHost(online = false)
        host.seedDraft("plan.md", "# Draft")
        val states = MutableStateFlow(Lifecycle.State.CREATED)
        val worker = launch { NotesOutboxWorker(host, emptyList()).run(states) }
        host.setOnline(true)
        runCurrent()
        assertTrue(host.writes.isEmpty())
        states.value = Lifecycle.State.STARTED
        runCurrent()
        assertEquals("A visible app sends even without focus (split screen)", 1, host.writes.size)
        worker.cancelAndJoin()
    }

    @Test
    fun p123_leavingTheScreenFinishesAStartedWriteAndHoldsTheNextOne() = runTest {
        val host = ScriptedNotesHost(online = true)
        val gate = host.holdWrites()
        host.seedDraft("a.md", "# First")
        host.seedDraft("b.md", "# Second")
        val worker = launch { NotesOutboxWorker(host).run(MutableStateFlow(Lifecycle.State.RESUMED)) }
        runCurrent()
        assertEquals(1, host.writes.size)

        worker.cancel()
        gate.complete(Unit)
        worker.join()
        assertEquals("The second draft must wait", listOf("a.md"), host.writes.map { it.path })
        val left = NotesOutboxRegistry.controllerFor(host).getSnapshot()
        assertEquals("The delivered draft is acknowledged, so it cannot be sent twice", listOf("b.md"), left.map { it.path })
        assertNull(left.single().inFlight)
    }

    @Test
    fun p123_conflictsWaitForThePersonAndAreNotSentAgain() = runTest {
        val host = ScriptedNotesHost(online = true)
        host.onWrite = { CoreValueResult.Success(NoteWriteOutcome.Conflict(document("plan.md", "# Hub"))) }
        host.seedDraft("plan.md", "# Phone")
        val worker = launch { NotesOutboxWorker(host, listOf(1_000L, 1_000L)).run(MutableStateFlow(Lifecycle.State.RESUMED)) }
        advanceTimeBy(60_000L)
        assertEquals(1, host.writes.size)
        val row = NotesOutboxRegistry.controllerFor(host).getSnapshot().single()
        assertEquals(NoteOutboxState.CONFLICT, row.state)
        assertEquals("# Phone", row.body)
        worker.cancelAndJoin()
    }

    // --- P2-91: inline note images ---

    @Test
    fun p291_attachmentImageRendersInlineThroughASignedNoteFileUrl() {
        val host = ScriptedNotesHost(online = true)
        host.notes["folder/plan.md"] = "Before\n\n![Site plan](/.attachments/0123456789abcdef.png)\n\nAfter"
        withNoteScreen(host, "folder/plan.md") { screen ->
            assertEquals(listOf(".attachments/0123456789abcdef.png" to null), host.mints.toList())
            assertEquals(listOf("/api/assets/signed-1"), host.fetches.toList())
            val image = screen.nodes().firstOrNull {
                it.config.getOrNull(SemanticsProperties.Role) == Role.Image &&
                    it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().contains("Site plan")
            }
            assertNotNull("The attachment must render as an image", image)
        }
    }

    @Test
    fun p291_imagesSplitFromProseAndKeepVideoAndCodeAsTheyWere() {
        val blocks = parseNoteMarkdownBlocks(
            """
            See ![A (1)](<a b.png> "Title") here
            - before ![In list](/.attachments/0123456789abcdef.png) after
            - ![Icon](https://img.example/i.png) Label
            > quoted ![q](q.png)
            [![Badge](https://img.example/b.svg)](https://example.com)
            ![Clip](clip.mp4)
            ${"`![not](an-image.png)`"}
            """.trimIndent(),
        )
        assertEquals(
            listOf(
                NoteMarkdownBlock.Paragraph("See"),
                NoteMarkdownBlock.Image("A (1)", "a b.png"),
                NoteMarkdownBlock.Paragraph("here"),
                NoteMarkdownBlock.BulletItem("before"),
                NoteMarkdownBlock.Image("In list", "/.attachments/0123456789abcdef.png"),
                NoteMarkdownBlock.Paragraph("after"),
                NoteMarkdownBlock.Image("Icon", "https://img.example/i.png"),
                NoteMarkdownBlock.BulletItem("Label"),
                NoteMarkdownBlock.Quote("quoted"),
                NoteMarkdownBlock.Image("q", "q.png"),
                NoteMarkdownBlock.Image("Badge", "https://img.example/b.svg"),
                NoteMarkdownBlock.MediaLink("▶ Clip", "clip.mp4"),
                NoteMarkdownBlock.Paragraph("`![not](an-image.png)`"),
            ),
            blocks,
        )
    }

    @Test
    fun p291_onlyAttachmentsWebAndDataImagesAreLoaded() {
        assertTrue(isNoteImageSource("folder/n.md", "../.attachments/0123456789abcdef.png"))
        assertTrue(isNoteImageSource("n.md", "https://example.com/a.png"))
        assertTrue(isNoteImageSource("n.md", "data:image/png;base64,AAAA"))
        assertFalse(isNoteImageSource("n.md", "../../etc/passwd"))
        assertFalse(isNoteImageSource("n.md", "file:///sdcard/a.png"))
        assertFalse(isNoteImageSource("n.md", "/api/assets/other-token"))
    }

    @Test
    fun p291_failedImageLoadsAgainAfterAReconnect() {
        val host = ScriptedNotesHost(online = true)
        host.notes["plan.md"] = "![Site plan](/.attachments/0123456789abcdef.png)"
        host.mintFailure = "Not connected."
        withNoteScreen(host, "plan.md") { screen ->
            assertEquals(1, host.mints.size)
            assertTrue("A failed image must not look loaded", host.fetches.isEmpty())
            host.setOnline(false)
            screen.pump()
            host.mintFailure = null
            host.setOnline(true)
            screen.pump()
            assertEquals("The image must be signed again without a tap", 1, host.fetches.size)
        }
    }

    // --- P2-48: formatted live editing ---
    @Test
    fun p248_presentationHidesMarksOnlyAwayFromTheCursorAndNeverChangesTheSource() {
        val source = "# Title\n> quote\n- item\n- [x] done\n1. [ ] todo\nA **b _c_** ~~d~~ `e*f*` [g](https://h.i/j_k_l) \\*x\\*\n```\n**raw**\n```"
        val idle = buildNoteLivePresentation(source, revealed = null)
        assertEquals("Title\nquote\n• item\n☑ done\n1. ☐ todo\nA b c d e*f* g \\*x\\*\n```\n**raw**\n```", idle.display)
        assertEquals(source, idle.source)
        fun styled(style: NoteLiveStyle) = idle.spans.filter { it.style == style }.map { idle.display.substring(it.start, it.end) }
        assertEquals(listOf("Title"), styled(NoteLiveStyle.HEADING_1))
        assertEquals(listOf("b c"), styled(NoteLiveStyle.BOLD))
        assertEquals(listOf("c"), styled(NoteLiveStyle.ITALIC))
        assertEquals(listOf("d"), styled(NoteLiveStyle.STRIKE))
        assertEquals(listOf("e*f*", "**raw**"), styled(NoteLiveStyle.CODE))
        assertEquals(listOf("g"), styled(NoteLiveStyle.LINK))
        assertEquals("https://h.i/j_k_l", idle.targets.filterIsInstance<NoteLiveTarget.Link>().single().href)

        val onTitle = buildNoteLivePresentation(source, noteLiveRevealedLines(source, TextRange(3)))
        assertTrue(onTitle.display.startsWith("# Title\nquote\n"))

        val escaped = buildNoteLivePresentation("[g](https://h.i/a\\_b)", revealed = null)
        assertEquals("https://h.i/a_b", (escaped.targets.single() as NoteLiveTarget.Link).href)
        val replaced = buildNoteLivePresentation("# T\r\nSome **bold** x", null).withDisplayedText("T\r\nSome brave x".replace("\r", ""))
        assertEquals("Accessibility edits keep the marks", "# T\r\nSome **brave** x", replaced?.text)
    }

    @Test
    fun p248_offsetsStayInRangeInOrderAndReachEveryLineEnd() {
        val sources = listOf(
            "", "# ", "**굵게**는 _기울임_\r\n- [ ] 할 일\r\n\r\n> 인용", "![](x.png)", "![pic](x.png) after", "**a", "- [x]", "***x***", "\n\n",
        )
        for (source in sources) {
            for (cursor in listOf(null) + (0..source.length)) {
                val live = buildNoteLivePresentation(source, cursor?.let { noteLiveRevealedLines(source, TextRange(it)) })
                val shown = (0..source.length).map(live::originalToTransformed)
                val back = (0..live.display.length).map(live::transformedToOriginal)
                assertEquals("source order: $source", shown.sorted(), shown)
                assertEquals("display order: $source", back.sorted(), back)
                assertTrue(shown.all { it in 0..live.display.length } && back.all { it in 0..source.length })
                assertEquals(live.display.length, shown.last())
                assertEquals(source.length, back.last())
                assertTrue("No cursor inside a CRLF", back.none { it in 1 until source.length && source[it - 1] == '\r' && source[it] == '\n' })
                if (cursor != null && !(cursor in 1 until source.length && source[cursor - 1] == '\r')) {
                    assertEquals("The cursor's own line maps exactly", cursor, live.transformedToOriginal(live.originalToTransformed(cursor)))
                }
            }
        }
    }

    @Test
    fun p248_typingKeepsTheLineBreaksOfTheNote() {
        fun edit(before: String, after: String, cursor: Int) = adaptNoteLiveInput(before, TextFieldValue(after, TextRange(cursor)))
        val typed = edit("a\r\nb", "a\n\r\nb", 2)
        assertEquals("a\r\n\r\nb", typed.text)
        assertEquals(TextRange(3), typed.selection)
        assertEquals("a\r\nx\r\ny\r\nb", edit("a\r\nb", "a\r\nx\ny\nb", 7).text)
        val joined = edit("a\r\nb", "a\rb", 2)
        assertEquals("Backspace removes the whole break", "ab", joined.text)
        assertEquals(TextRange(1), joined.selection)
        assertEquals("Pasted breaks take the note's own", "one\ntwo", edit("one", "one\r\ntwo", 8).text)
        val composing = TextFieldValue("한ㄱ", TextRange(2), composition = TextRange(1, 2))
        assertSame("Plain typing must keep the IME composition", composing, adaptNoteLiveInput("한", composing))
        val mixed = TextFieldValue("a\r\nb\nc\n", TextRange(7))
        assertSame("Mixed breaks stay raw", mixed, adaptNoteLiveInput("a\r\nb\nc", mixed))
        val lastBreakGone = TextFieldValue("ab\n", TextRange(3))
        assertEquals("ab\r\n", adaptNoteLiveInput("ab", lastBreakGone, sessionBreak = "\r\n").text)
    }

    @Test
    fun p248_enterContinuesListsAndLeavesAnEmptyItem() {
        fun enter(text: String, at: Int = text.length, lineBreak: String = "\n") = adaptNoteLiveInput(
            text,
            TextFieldValue(text.substring(0, at) + lineBreak + text.substring(at), TextRange(at + lineBreak.length)),
        )
        assertEquals("- one\n- ", enter("- one").text)
        assertEquals("  9. one\n  10. ", enter("  9. one").text)
        val task = enter("- [x] one")
        assertEquals("- [x] one\n- [ ] ", task.text)
        assertEquals(TextRange(task.text.length), task.selection)
        assertEquals("- a\n- bc", enter("- abc", at = 3).text)
        assertEquals("- one\n", enter("- one\n- ").text)
        assertEquals("```\n- one\n", enter("```\n- one").text)
        assertEquals("plain\n", enter("plain").text)
        assertEquals("- a\r\n- b\r\n- ", enter("- a\r\n- b", lineBreak = "\r\n").text)
    }

    @Test
    fun p248_toolbarCommandsToggleAndKeepTheSelection() {
        fun format(text: String, start: Int, end: Int, command: NoteFormatCommand) = applyNoteFormatCommand(text, start, end, command)
        val bold = format("hello world", 6, 11, NoteFormatCommand.BOLD)
        assertEquals("world", bold.text.substring(bold.anchor, bold.cursor))
        val both = format(bold.text, bold.anchor, bold.cursor, NoteFormatCommand.ITALIC)
        assertEquals("hello ***world***", both.text)
        assertEquals("hello *world*", format(both.text, both.anchor, both.cursor, NoteFormatCommand.BOLD).text)
        assertEquals("hello world", format(bold.text, bold.anchor, bold.cursor, NoteFormatCommand.BOLD).text)
        assertEquals("a", format("**a**", 0, 5, NoteFormatCommand.BOLD).text)
        assertEquals("", format("****", 2, 2, NoteFormatCommand.BOLD).text)

        assertEquals("## T", format("# T", 3, 3, NoteFormatCommand.HEADING).text)
        assertEquals("T", format("### T", 5, 5, NoteFormatCommand.HEADING).text)
        assertEquals("- a\n\n- b", format("a\n\nb", 0, 4, NoteFormatCommand.BULLET).text)
        assertEquals("a\n\nb", format("- a\n\n- b", 0, 8, NoteFormatCommand.BULLET).text)
        assertEquals("- [ ] a", format("- a", 3, 3, NoteFormatCommand.TASK).text)
        val untask = format("- [x] a", 7, 7, NoteFormatCommand.TASK)
        assertEquals("- a" to 3, untask.text to untask.cursor)
        assertEquals("- a\r\n- b\r\n", format("a\r\nb\r\n", 0, 4, NoteFormatCommand.BULLET).text)
    }

    @Test
    fun p248_tappingACheckboxTogglesItWithoutFocusingTheField() {
        val host = ScriptedNotesHost(online = true)
        host.notes["plan.md"] = "Intro\n\n- [ ] Ship it"
        withNoteScreen(host, "plan.md") { screen ->
            screen.click("Edit markdown")
            screen.tapEditorText(displayOffset = "Intro\n\n".length)
            assertEquals("Intro\n\n☑ Ship it", screen.editorText())
            assertFalse(screen.editor()!!.config.getOrNull(SemanticsProperties.Focused) == true)
            screen.click("Show markdown")
            assertEquals("Intro\n\n- [x] Ship it", screen.editorText())
        }
    }

    @Test
    fun p248_focusRevealsMarksOnTheCursorLineAndMixedBreaksStayRaw() {
        val host = ScriptedNotesHost(online = true)
        host.notes["plan.md"] = "# Title\n\n**end**"
        host.notes["mixed.md"] = "# A\r\nb\nc"
        withNoteScreen(host, "plan.md") { screen ->
            screen.click("Edit markdown")
            screen.editor()!!.config[SemanticsActions.RequestFocus].action!!.invoke()
            screen.pump()
            assertEquals("Title\n\n**end**", screen.editorText())
            val cursor = screen.editor()!!.config[SemanticsProperties.TextSelectionRange]
            assertEquals("The cursor counts the reported text", TextRange(screen.editorText()!!.length), cursor)
        }
        withNoteScreen(host, "mixed.md") { screen ->
            screen.click("Edit markdown")
            assertEquals("# A\r\nb\nc", screen.editorText())
        }
    }

    @Test
    fun p248_editingOpensAFormattedEditableFieldAndTogglesToRawMarkdown() {
        val host = ScriptedNotesHost(online = true)
        val body = "# Title\n\nSome **bold** text"
        host.notes["plan.md"] = body
        withNoteScreen(host, "plan.md") { screen ->
            screen.click("Edit markdown")
            assertEquals("Live mode must stay editable", "Title\n\nSome bold text", screen.editorText())
            screen.click("Show markdown")
            assertEquals(body, screen.editorText())

            screen.click("Show markdown")
            screen.editor()!!.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("Title\n\nSome bold words"))
            screen.pump()
            screen.click("Show markdown")
            assertEquals("# Title\n\nSome **bold** words", screen.editorText())
            screen.click("Undo")
            assertEquals("Undo must restore the exact source", body, screen.editorText())
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE) // The legacy mode has no Region, which Compose finds visible nodes with.
    @Config(qualifiers = "w412dp-h2400dp")
    fun p248_aLongChecklistOffersAccessibilityActionsThatHitTheRightItem() {
        val host = ScriptedNotesHost(online = true)
        val body = ((1..39) + 39).joinToString("\n") { "- [ ] Task $it" }
        host.notes["plan.md"] = body
        withNoteScreen(host, "plan.md") { screen ->
            screen.click("Edit markdown")
            // Compose refuses 32 or more custom actions and runs the first one with the chosen label.
            val (provider, id) = screen.accessibilityProvider() to screen.editor()!!.id
            val offered = provider.createAccessibilityNodeInfo(id)!!.actionList.filter { it.label?.startsWith("Unchecked: ") == true }
            assertEquals((10..39).map { "Unchecked: Task $it" } + "Unchecked: Task 39 (2)", offered.map { it.label })
            provider.performAction(id, offered.last().id, null)
            screen.pump()
            screen.click("Show markdown")
            assertEquals(body.substringBeforeLast("- [ ]") + "- [x] Task 39", screen.editorText())
        }
    }

    @Test
    fun p248_accessibilityTextOnlyReplacesPlainText() {
        val source = "See ![diagram](/.attachments/0123456789abcdef.png) now"
        val live = buildNoteLivePresentation(source, revealed = null)
        for (text in listOf("See Diagram now", "See diaXgram now", "See photo now", "See diag now", "See  now", "Other")) {
            assertNull("Refused: $text", live.withDisplayedText(text))
        }
        assertNull(buildNoteLivePresentation("- [ ] a\n- [ ] b", null).withDisplayedText("☐ A\n☐ B"))
        assertNull(buildNoteLivePresentation("go [here](https://b.c) now", null).withDisplayedText("Go here Now"))
        assertNull("No stray marks", buildNoteLivePresentation("a **b** c", null).withDisplayedText("a  c"))
        assertEquals(source.replace("See", "Look at"), live.withDisplayedText("Look at diagram now")?.text)
        assertEquals("$source!", live.withDisplayedText("See diagram now!")?.text)
        assertEquals("Clearing the field is deliberate", "", live.withDisplayedText("")?.text)
        val names = noteLiveActionNames(buildNoteLivePresentation("- [ ] a\n- [x] a\n- [ ] a (2)\n[a](https://b.c)", null)).values
        assertEquals(listOf("a", "a (2)", "a (2) (2)", "a (3)"), names.toList())
    }

    // --- Harness ---
    private class ScriptedNotesHost(online: Boolean) : GoatCoreClient by PreviewGoatCoreClient() {
        private val snapshots = MutableStateFlow(snapshot(online))
        private val drafts = linkedMapOf<Pair<String, String>, NoteOutboxRow>()
        val notes = linkedMapOf<String, String>()
        val writes = CopyOnWriteArrayList<NoteWriteRequest>()
        val mints = CopyOnWriteArrayList<Pair<String, String?>>()
        val fetches = CopyOnWriteArrayList<String>()
        var canWrite = true
        var mintFailure: String? = null
        var onWrite: (suspend (NoteWriteRequest) -> CoreValueResult<NoteWriteOutcome>)? = null

        override val workspace get() = snapshots

        fun setOnline(online: Boolean) {
            snapshots.value = snapshot(online)
        }
        fun seedDraft(path: String, body: String) {
            drafts[ENV to path] = NoteOutboxRow(ENV, path, body, NoteStatus.IDEA, null, 10L)
        }

        fun draftCount(): Int = drafts.size
        /** Every write waits until the returned gate opens, then succeeds. */
        fun holdWrites(): CompletableDeferred<Unit> = CompletableDeferred<Unit>().also { gate ->
            onWrite = { request ->
                gate.await()
                CoreValueResult.Success(NoteWriteOutcome.Saved(document(request.path, request.body)))
            }
        }

        override suspend fun loadNotesEnvironmentAccess(environmentId: String): CoreValueResult<NotesEnvironmentAccess> {
            val online = snapshots.value.hosts.single().isOnline
            return CoreValueResult.Success(NotesEnvironmentAccess(canWrite = online && canWrite, connected = online, knownEnvironment = true))
        }

        override suspend fun readNote(environmentId: String, path: String): CoreValueResult<NoteDocumentItem> =
            notes[path]?.let { CoreValueResult.Success(document(path, it)) } ?: CoreValueResult.Failure("Note not found on the computer.")

        override suspend fun writeNote(environmentId: String, input: NoteWriteRequest): CoreValueResult<NoteWriteOutcome> {
            writes += input
            onWrite?.let { return it(input) }
            notes[input.path] = input.body
            return CoreValueResult.Success(NoteWriteOutcome.Saved(document(input.path, input.body)))
        }

        override suspend fun mintNoteFileUrl(
            environmentId: String, path: String, disposition: String?,
        ): CoreValueResult<NoteFileMintResult> {
            mints += path to disposition
            mintFailure?.let { return CoreValueResult.Failure(it) }
            return CoreValueResult.Success(NoteFileMintResult("/api/assets/signed-${mints.size}", Long.MAX_VALUE))
        }

        override suspend fun fetchMediaBytes(environmentId: String, urlPath: String): CoreValueResult<MediaBinaryPayload> {
            fetches += urlPath
            return CoreValueResult.Success(MediaBinaryPayload(PNG, "image/png"))
        }

        override suspend fun listNoteOutboxRows(environmentId: String?): CoreValueResult<List<NoteOutboxRow>> =
            CoreValueResult.Success(drafts.values.toList())

        override suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> {
            drafts[row.environmentId to row.path] = row
            return CoreValueResult.Success(Unit)
        }

        override suspend fun removeNoteOutboxRow(environmentId: String, path: String): CoreValueResult<Unit> {
            drafts.remove(environmentId to path)
            return CoreValueResult.Success(Unit)
        }

        private fun update(environmentId: String, path: String, change: (NoteOutboxRow) -> NoteOutboxRow?): NoteOutboxRow? {
            val key = environmentId to path
            val next = change(drafts.getValue(key))
            if (next == null) drafts.remove(key) else drafts[key] = next
            return next
        }

        override suspend fun markNoteOutboxInFlight(environmentId: String, path: String): CoreValueResult<NoteOutboxRow> =
            CoreValueResult.Success(update(environmentId, path, ::markNoteInFlight)!!)

        override suspend fun ackNoteOutboxRow(
            environmentId: String, path: String, sentUpdatedAtMs: Long, newRevision: String,
        ): CoreValueResult<NoteOutboxRow?> =
            CoreValueResult.Success(update(environmentId, path) { acknowledgeNote(it, sentUpdatedAtMs, newRevision) })

        override suspend fun enqueueNoteOutboxRow(
            environmentId: String, path: String, body: String, status: NoteStatus?, baseRevision: String?,
            nowMs: Long, title: String?, tags: List<String>,
        ): CoreValueResult<NoteOutboxRow> {
            val edit = NoteEdit(environmentId, path, body, status, baseRevision, nowMs)
            val next = enqueueNote(drafts.values.toList(), edit).last()
            drafts[environmentId to path] = next
            return CoreValueResult.Success(next)
        }

        override suspend fun markNoteOutboxConflict(
            environmentId: String, path: String, current: NoteDocumentItem,
        ): CoreValueResult<NoteOutboxRow> = CoreValueResult.Success(update(environmentId, path) { conflictNote(it, current) }!!)

        override suspend fun clearNoteOutboxInFlight(environmentId: String, path: String): CoreValueResult<NoteOutboxRow?> =
            CoreValueResult.Success(update(environmentId, path) { it.copy(inFlight = null) })

        override suspend fun isNotesEnvironmentRevoked(environmentId: String): CoreValueResult<Boolean> =
            CoreValueResult.Success(false)
    }

    /** Runs Compose on its own recomposer and frame clock, so state other test classes leave behind cannot stall it. */
    private class NoteScreenHarness(val controller: ActivityController<ComponentActivity>, val navigator: GoatNavigator) {
        private val frameClock = BroadcastFrameClock()
        private val scope = CoroutineScope(Job() + Dispatchers.Unconfined + frameClock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameTimeNanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        }

        fun setContent(content: @Composable () -> Unit) {
            val view = ComposeView(controller.get())
            view.setParentCompositionContext(recomposer)
            view.setContent(content)
            controller.get().setContentView(view)
            pump()
        }

        fun close() {
            recomposer.cancel()
            scope.cancel()
        }

        @OptIn(ExperimentalComposeUiApi::class)
        fun pump(frames: Int = 40) {
            repeat(frames) {
                Snapshot.sendApplyNotifications()
                frameTimeNanos += 16_000_000L
                frameClock.sendFrame(frameTimeNanos)
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
                roots().forEach { it.measureAndLayoutForTest() }
            }
        }

        /** A dialog is a window of its own, over the page. */
        private fun roots() = listOfNotNull(ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window, controller.get().window)
            .flatMap { findComposeRoots(it.decorView) }

        fun nodes(): List<SemanticsNode> = findComposeRoots(controller.get().window.decorView)
            .flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }

        fun editor(): SemanticsNode? = nodes().firstOrNull { it.config.getOrNull(SemanticsActions.SetText) != null }

        fun editorText(): String? = editor()?.config?.getOrNull(SemanticsProperties.EditableText)?.text

        fun accessibilityProvider() = (findComposeRoots(controller.get().window.decorView).first() as View).accessibilityNodeProvider

        /** Taps the middle of one displayed character through real touch events. */
        fun tapEditorText(displayOffset: Int) {
            val layouts = mutableListOf<TextLayoutResult>()
            val node = editor()!!
            node.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(layouts)
            val inset = 16f * controller.get().resources.displayMetrics.density
            val point = node.positionInRoot + layouts.single().getBoundingBox(displayOffset).center + Offset(inset, inset)
            val view = findComposeRoots(controller.get().window.decorView).first() as View
            val downTime = SystemClock.uptimeMillis()
            for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
                val event = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), action, point.x, point.y, 0)
                event.source = InputDevice.SOURCE_TOUCHSCREEN
                view.dispatchTouchEvent(event)
                event.recycle()
                pump(frames = 2)
            }
            pump()
        }

        fun click(label: String) {
            val merged = roots()
                .flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }
            val node = merged.firstOrNull { node ->
                node.config.getOrNull(SemanticsActions.OnClick) != null && (
                    node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
                        node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().contains(label)
                    )
            } ?: error("No clickable node '$label'")
            node.config[SemanticsActions.OnClick].action!!.invoke()
            pump()
        }
    }

    private fun withNoteScreen(host: GoatCoreClient, path: String, block: (NoteScreenHarness) -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val screen = NoteScreenHarness(controller, navigator)
        try {
            screen.setContent {
                GoatNativeTheme(darkTheme = false) {
                    CompositionLocalProvider(
                        LocalGoatNavigator provides navigator,
                        LocalUnsavedForms provides navigator,
                        LocalMediaDecodeDispatcher provides Dispatchers.Unconfined,
                    ) {
                        NoteDestination(GoatRoute.Note(ENV, path), host)
                    }
                }
            }
            block(screen)
        } finally {
            screen.close()
            controller.pause().stop().destroy()
        }
    }

    private companion object {
        const val ENV = "env-notes"

        val PNG: ByteArray = ByteArrayOutputStream().also {
            Bitmap.createBitmap(32, 24, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, it)
        }.toByteArray()

        fun snapshot(online: Boolean) = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = "Studio Hub",
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(HostConnectionSummary(ENV, "Studio Hub", ConnectionRouteKind.PEN_RELAY, "", isActive = true, isOnline = online)),
        )

        fun document(path: String, body: String) = NoteDocumentItem(
            path = path,
            folder = path.substringBefore('/', "").ifEmpty { null },
            title = path,
            status = NoteStatus.IDEA,
            revision = body.hashCode().toString(),
            updatedAt = "2026-12-22T00:00:00Z",
            body = body,
        )
    }
}
