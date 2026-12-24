package si.goat.mobile

import android.os.Looper
import android.view.MotionEvent
import android.view.View
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import java.io.File
import java.io.IOException
import java.net.SocketTimeoutException
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.random.Random
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import org.w3c.dom.Element
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.TurnThreadCreatedTarget
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadChildKind
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.agents.projectThreadAgentsSheetSections
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.features.threads.composer.ComposerInlineTokenVisualTransformation
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import si.goat.mobile.features.threads.detail.CollapsibleUserMessageBody
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import si.goat.mobile.features.threads.detail.SessionClearedDividerRow
import si.goat.mobile.features.threads.detail.StandingInstructionsBlock
import si.goat.mobile.features.threads.detail.StandingInstructionsRow
import si.goat.mobile.features.threads.detail.ThreadAssistantFooter
import si.goat.mobile.features.threads.detail.ThreadAssistantMessageRow
import si.goat.mobile.features.threads.detail.ThreadFeedLoadState
import si.goat.mobile.features.threads.detail.ThreadNotice
import si.goat.mobile.features.threads.detail.ThreadPendingQuestionCard
import si.goat.mobile.features.threads.detail.ThreadQuestionDraftView
import si.goat.mobile.features.threads.detail.ThreadRunFoldRowWithDiff
import si.goat.mobile.features.threads.detail.ThreadUserMessageFooter
import si.goat.mobile.features.threads.detail.ThreadUserMessageRow
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.TurnDiffStat
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCards
import si.goat.mobile.features.threads.detail.blockLineStart
import si.goat.mobile.features.threads.detail.bubbleColors
import si.goat.mobile.features.threads.detail.resolveTurnThreadCardPresentation
import si.goat.mobile.features.threads.detail.withoutFrontMatter
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

private const val PHONE = "w411dp-h891dp-xhdpi"

/** Lane B23-A6: what the person wrote reads as Markdown, notices are in their language, and nothing technical leaks. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = PHONE, instrumentedPackages = ["si.goat.mobile.beta23bubbles"])
class Beta23ThreadBubblesErrorsL10nTest : Beta22ThreadSteerSyncHarness() {
    private val resources get() = RuntimeEnvironment.getApplication().resources

    private val res get() = listOf("src/main/res", "app/src/main/res", "apps/mobile-android/app/src/main/res").map(::File).first { it.isDirectory }

    private fun screen(content: @Composable () -> Unit, verify: Beta22TestScreen.() -> Unit) {
        ShadowChoreographer.setPaused(false) // The harness pauses it for its own screens; here the view must be laid out at once.
        val shown = Beta22TestScreen {
            root = LocalView.current
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) { content() }
            }
        }
        try {
            shown.settle()
            shown.verify()
        } finally {
            shown.close()
        }
    }

    private var root: View? = null

    /** Texts and spoken labels: a button with only an icon has no text. */
    private fun labels(): List<String> = (root as ViewRootForTest).semanticsOwner.getAllSemanticsNodes(mergingEnabled = false).flatMap { node ->
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } + node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
    }

    private fun message(text: String, kind: ThreadMessageKind = ThreadMessageKind.USER) = ThreadFeedItem("m1", kind, "", text, "9:41", createdAtEpochMs = 1)

    private fun bubble(text: String, footer: ThreadUserMessageFooter = ThreadUserMessageFooter(null, false), onOpenActions: (() -> Unit)? = null, verify: Beta22TestScreen.() -> Unit) =
        screen({ ThreadUserMessageRow(message(text), footer, onCopy = {}, onOpenThreadLink = {}, onOpenActions = onOpenActions) }, verify)

    private fun Beta22TestScreen.isHighlighted(line: String, token: String): Boolean {
        val shown = textLayout(line).layoutInput.text
        val at = line.indexOf(token)
        return shown.spanStyles.any { it.start == at && it.end == at + token.length && it.item.background != Color.Unspecified }
    }

    // ---- RM-16 ----

    private val everything = """
        Use ${'$'}cxc-loop on this

        | Name | State |
        |---|---|
        | Build | Green |

        > Quoted @src/Main.kt here

        ---

        3. Third step
        4. Fourth step

        $$
        E = mc^2
        $$

        <details>
        <summary>More</summary>

        Hidden ${'$'}goat text

        | Inner | Cell |
        |---|---|
        | a | b |

        </details>
    """.trimIndent()

    @Test
    fun rm16_aMessageReadsAsMarkdownAndKeepsItsTokens() = bubble(everything) {
        assertEquals("A long message is folded, and a folded part has no height", 0f, heightOf("mc^2"))
        click("Show full message")
        val shown = texts()
        for (cell in listOf("Name", "State", "Build", "Green")) assertTrue("Cell $cell in $shown", has(cell))
        assertTrue("A quote has no marker: $shown", has("Quoted @src/Main.kt here"))
        for (part in listOf("3.", "Third step", "4.", "Fourth step", "More")) assertTrue("$part in $shown", has(part))
        assertTrue("The formula is drawn", heightOf("mc^2") > 0f)
        for (raw in listOf("|---", "> Quoted", "$$", "<details>", "<summary>")) assertTrue("\"$raw\" is on screen: $shown", shown.none { raw in it })
        assertFalse("A rule is a line", has("---"))

        assertTrue("The skill stands out", isHighlighted("Use ${'$'}cxc-loop on this", "${'$'}cxc-loop"))
        assertTrue("So does a file in a quote", isHighlighted("Quoted @src/Main.kt here", "@src/Main.kt"))

        assertFalse("A closed fold hides its text", has("Hidden ${'$'}goat text"))
        click("More")
        assertTrue("The fold opens: ${texts()}", has("Hidden ${'$'}goat text"))
        assertTrue("Tokens in a fold stand out too", isHighlighted("Hidden ${'$'}goat text", "${'$'}goat"))
        assertTrue("A table in a fold is a table", has("Inner") && has("Cell"))
        assertTrue(texts().none { "|---" in it })
    }

    @Test
    fun rm16_plainMarkdownAndMentionsReadRight() {
        bubble("# Plan\n\n- first\n- second\n\n| A | B |\n|---|---|\n| 1 | 2 |") {
            for (part in listOf("Plan", "first", "second", "A", "2")) assertTrue("$part in ${texts()}", has(part))
        }
        val sent = ComposerContextWireCodec.expandCapabilityMentionsForSend("[@Browser](capability:browser) 네이버 열어줘\n\n> 인용")
        assertTrue("goat_context" in sent)
        bubble(sent) {
            assertTrue("The name of the mention: ${texts()}", has("@Browser 네이버 열어줘"))
            assertTrue("인용 in ${texts()}", has("인용"))
            for (raw in listOf("goat_context", "[Capability:", "goat-context://")) assertTrue(raw, texts().none { raw in it })
        }
    }

    @Test
    fun rm16_aNumberedListWithTokensKeepsItsNumbers() = bubble("7. run ${'$'}cxc-loop\n8. stop\n\n/status is no command here") {
        for (part in listOf("7.", "run ${'$'}cxc-loop", "8.", "stop")) assertTrue("$part in ${texts()}", has(part))
        assertTrue(isHighlighted("run ${'$'}cxc-loop", "${'$'}cxc-loop"))
        assertFalse(isHighlighted("/status is no command here", "/status"))
    }

    /** The Rust parser, which tests do not load, reports a block after its spaces. Cut there, "b" would nest under "a". */
    @Test
    fun rm16_aBlockIsCutAtTheStartOfItsLine() {
        val text = "Intro\n\n  - a\n  - b"
        assertEquals(7, blockLineStart(text, text.indexOf("- a")))
        assertEquals(7, blockLineStart(text, 7))
        assertEquals("Not at a line start, so it stays", 3, blockLineStart("a  b", 3))
        assertEquals(0, blockLineStart("   1. a", 3))
        assertEquals(text.length, blockLineStart(text, 99))
        bubble("$text\n\nRun ${'$'}cxc-loop") { for (item in listOf("a", "b")) assertTrue("$item in ${texts()}", has(item)) }
    }

    @Test
    fun rm16_aQuoteKeepsItsListAndTable() = bubble("> 1. rotate the key\n> 2. deploy ${'$'}goat\n>\n> | A | B |\n> |---|---|\n> | 1 | 2 |\n>\n> > inner") {
        for (part in listOf("1.", "rotate the key", "2.", "deploy ${'$'}goat", "A", "inner")) assertTrue("$part in ${texts()}", has(part))
        assertTrue(isHighlighted("deploy ${'$'}goat", "${'$'}goat"))
        assertTrue("${texts()}", texts().none { ">" in it || "|--" in it })
    }

    @Test
    fun rm16_textBetweenTwoRulesStays() {
        assertEquals("\n---\nnote\n---", withoutFrontMatter("---\nnote\n---"))
        assertEquals("a\n---", withoutFrontMatter("a\n---"))
        for (text in listOf("---\nnote\n---\nend", "> ---\n> note\n> ---\n>\tend", "<details open>\n<summary>s</summary>\n\n---\nnote\n---\nend\n\n</details>")) {
            bubble(text) { for (part in listOf("note", "end")) assertTrue("$part of <$text> in ${texts()}", has(part)) }
        }
    }

    @Test
    fun rm16_shellTextAndPricesStayAsTyped() {
        for (text in listOf("PATH=${'$'}{HOME}/bin:${'$'}{PATH}", "from ${'$'}x to ${'$'}y")) bubble("$text\n\n> $text") { assertEquals("${texts()}", 2, count(text)) }
    }

    @Test
    fun rm16_linesShowOnTheBubble() {
        for (colors in listOf(GoatTokens.LightColors, GoatTokens.DarkColors)) {
            val shown = bubbleColors(colors)
            for (line in listOf(shown.border, shown.divider)) {
                val (a, b) = listOf(line.compositeOver(colors.groupedCard), colors.groupedCard).map { it.luminance() + 0.05f }.sortedDescending()
                assertTrue("dark=${colors.isDark}: ${a / b}", a / b >= 1.4f)
            }
            assertEquals("Everything else is the theme's", colors, shown.copy(border = colors.border, divider = colors.divider))
        }
    }

    /** Selectable text would take the long press, and the message actions would never open. */
    @Test
    fun rm16_aLongPressOnTheTextStillOpensTheActions() {
        for (text in listOf("Only words here, long enough to press", "> A quote, long enough to press")) {
            var opened = 0
            screen({
                Column { ThreadUserMessageRow(message(text), ThreadUserMessageFooter(null, false), {}, {}, onOpenActions = { opened++ }) }
            }) {
                val target = checkNotNull(root)
                val density = resources.displayMetrics.density
                fun touch(action: Int, at: Long) = MotionEvent.obtain(0L, at, action, target.width - 40 * density, 22 * density, 0).let { target.dispatchTouchEvent(it); it.recycle() }
                touch(MotionEvent.ACTION_DOWN, 0L)
                settleUntil { shadowOf(Looper.getMainLooper()).idle(); opened > 0 }
                touch(MotionEvent.ACTION_UP, 900L)
                settle()
                assertEquals(text, 1, opened)
            }
        }
    }

    // ---- RM-29 ----

    @Test
    @Config(qualifiers = "ko-rKR-$PHONE")
    fun rm29_theCodeBlockSpeaksTheLanguageOfThePhone() = bubble("```\nval a = 1\n```") {
        assertTrue("복사 in ${texts()}", has("복사"))
        assertFalse(has("Copy"))
        assertTrue("The block without a language: ${texts()}", has("코드"))
        click("복사")
        assertTrue("복사됨 in ${texts()}", has("복사됨"))
        assertFalse(has("Copied"))
    }

    // ---- UX-05 ----

    private val field = ComposerInlineTokenVisualTransformation(GoatTokens.DarkColors)

    @Test
    fun ux05_everyLinkFormShowsItsNameOnly() {
        val forms = mapOf(
            "[@Browser](capability:browser)" to "@Browser",
            "[Label](goat-context://v1/review-comment/abc_1)" to "Label",
            "[Label](t3-context://v1/review-comment/abc_1)" to "Label",
            "[배포 점검](goat-thread://v1/thr_1)" to "배포 점검",
            "[Old link](t3-thread://v1/thr_1)" to "Old link",
            "[Thread: Fix &#91;CI&#93;](thread:mac:thr_1)" to "Thread: Fix [CI]",
        )
        for ((link, name) in forms) {
            assertEquals("앞 $name 뒤", field.filter(AnnotatedString("앞 $link 뒤")).text.text)
        }
        assertEquals("[site](https://a.b) stays", field.filter(AnnotatedString("[site](https://a.b) stays")).text.text)
    }

    @Test
    fun ux05_offsetsHoldForAnyMixOfHangulAndLinks() {
        val pieces = listOf(
            "[@Browser](capability:browser)", "[배포](goat-thread://v1/thr_1)", "[Old](t3-thread://v1/t)", "[L](goat-context://v1/k/i)",
            "한", "ㅎ", "하", " ", "\n", "👩‍💻", "a", "${'$'}skill ", "@file ", "](", "[", ")", "`",
        )
        val random = Random(23)
        repeat(3_000) {
            val text = (0 until random.nextInt(1, 9)).joinToString("") { pieces.random(random) }
            val shown = field.filter(AnnotatedString(text))
            val links = ComposerMentionLinks.find(text)
            val map = shown.offsetMapping
            var last = 0
            for (at in 0..text.length) {
                val to = map.originalToTransformed(at)
                assertTrue("$at of <$text>", to in last..shown.text.length)
                if (links.none { at > it.start && at < it.end }) assertEquals("There and back at $at of <$text>", at, map.transformedToOriginal(to))
                last = to
            }
            assertEquals(shown.text.length, last)
            last = 0
            for (at in 0..shown.text.length) {
                val from = map.transformedToOriginal(at)
                assertTrue("$at of <$text>", from in last..text.length)
                assertTrue("The caret is never inside an address", links.none { from > it.start && from < it.end })
                last = from
            }
            // One jamo typed at the end, still composing: the text passes through as the keyboard sent it.
            val before = TextFieldValue(text, TextRange(text.length))
            val typed = TextFieldValue(text + "ㅎ", TextRange(text.length + 1), TextRange(text.length, text.length + 1))
            assertSame(typed, ComposerMentionLinks.keepWhole(before, typed))
        }
    }

    // ---- UX-08 ----

    private class FailingClient(private val error: Throwable, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>): CoreActionResult = throw error
        override suspend fun stopThreadRun(threadId: String): CoreActionResult = throw error
        override suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection): CoreActionResult = throw error
        override suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult = throw error
        override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult = throw error
        override suspend fun refreshWorkspace(): CoreActionResult = throw error
    }

    private val technical = Regex("""Exception|\b\w+Error\b|java\.|kotlin""")

    private fun assertPlain(what: String, message: String?) {
        assertTrue("$what says something", !message.isNullOrBlank())
        assertFalse("$what: $message", technical.containsMatchIn(message.orEmpty()))
    }

    private fun noticesOf(error: Throwable, check: (String, String?) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val vm = ThreadViewModel("thread-m3b", FailingClient(error), backgroundScope, resolveComposerText = { it.resolve(resources) })
        fun after(what: String, act: () -> Unit) {
            vm.dismissFeedback()
            act()
            runCurrent()
            check(what, vm.uiState.value.feedbackMessage)
        }
        vm.updateDraftText("Keep me")
        after("send") { vm.sendMessage() }
        assertEquals("The draft stays", "Keep me", vm.uiState.value.draftText)
        after("stop") { vm.stopRun() }
        after("model") { vm.updateComposerSelection(ComposerSelection()) }
        after("retry") { vm.retryOutbox("o1") }
        check("the row of the message", vm.uiState.value.actionErrors["o1"])
        after("cancel") { vm.cancelOutbox("o1") }
        after("load") { vm.retryLoad() }
    }

    @Test
    fun ux08_noNoticeNamesAnException() {
        for (error in listOf(IOException("socket reset"), IllegalStateException("java.lang.boom"), SocketTimeoutException(), OutOfMemoryError())) {
            noticesOf(error, ::assertPlain)
        }
    }

    @Test
    @Config(qualifiers = "ko-rKR-$PHONE")
    fun ux08_noticesAreInTheLanguageOfThePhone() = noticesOf(IOException("socket reset")) { what, message ->
        assertPlain(what, message)
        assertTrue("$what: $message", message.orEmpty().any { it in '가'..'힣' })
    }

    @Test
    fun ux08_whatOtherPartsReportIsCleanedToo() = runTest(UnconfinedTestDispatcher()) {
        val vm = ThreadViewModel("thread-m3b", PreviewGoatCoreClient(), backgroundScope, resolveComposerText = { it.resolve(resources) })
        fun shownFor(message: String): String? { vm.showFeedback(message); runCurrent(); return vm.uiState.value.feedbackMessage }
        assertEquals("Could not archive side chat.", shownFor("Could not archive side chat (IOException)."))
        assertEquals("Could not send message. Draft preserved.", shownFor("Could not send message (SendError). Draft preserved."))
        assertPlain("a host refusal", shownFor("java.io.IOException: Connection reset by peer"))
        assertPlain("a wrapped error", shownFor("Failed: kotlinx.coroutines.TimeoutCancellationException: Timed out"))
        for (own in listOf("The error (E42) came from the host.", "Exception handling is on.", "Fix the Error first (see log).", "Request failed (Error: insufficient credits).", "Could not open AppError.kt")) assertEquals(own, shownFor(own))

        val absent = object : GoatCoreClient by PreviewGoatCoreClient() {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = MutableStateFlow(null)
        }
        val empty = ThreadViewModel("thread-x", absent, backgroundScope, resolveComposerText = { it.resolve(resources) })
        empty.markInitialLoadFailed("java.net.ConnectException: refused")
        runCurrent()
        assertPlain("the page that did not load", (empty.uiState.value.feedLoadState as ThreadFeedLoadState.Error).message)
    }

    /** These write their own message, past the view model that would clean it. */
    @Test
    fun ux08_theFilesBesideTheViewModelNameNoExceptionEither() {
        val main = File(res, "../java/si/goat/mobile/features/threads/detail")
        for (name in listOf("ThreadViewModel", "ThreadOperationsController", "ThreadChildApprovals", "FileChangeInlineDiffLoader")) {
            assertFalse(name, "simpleName" in File(main, "$name.kt").readText())
        }
        assertTrue("ThreadNoticeText.clean(feedSlice.errorMessage" in File(main, "ThreadComposerSection.kt").readText())
    }

    @Test
    fun ux08_theEnglishOfANoticeIsTheEnglishOfItsResource() {
        for (notice in ThreadNotice.entries) assertEquals(notice.name, resources.getString(notice.id), notice.english)
    }

    // ---- The offline notice ----

    private inner class OutboxClient : GoatCoreClient by PreviewGoatCoreClient() {
        var observed = 0
        var showsRows = true
        val thread = MutableStateFlow<ThreadDetailSnapshot?>(snapshot())
        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = thread.also { observed++ }
        override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>): CoreActionResult = queued(text)
        override suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult = CoreActionResult.QueuedOffline(outboxId, "Queued for retry once host reconnects.")
        private fun queued(id: String): CoreActionResult {
            if (showsRows) update { it + OutboxMessageItem(id = id, threadId = key, text = id, status = OutboxStatus.QUEUED) }
            return CoreActionResult.QueuedOffline(id, "Queued in offline outbox; will send when host reconnects.")
        }
        fun update(change: (List<OutboxMessageItem>) -> List<OutboxMessageItem>) { thread.value = thread.value!!.let { it.copy(outbox = change(it.outbox)) } }
        fun deliver(id: String) = update { list -> list.filterNot { it.id == id } }
    }

    @Test
    fun theOfflineNoticeGoesWhenItsMessageIsDelivered() = runTest(UnconfinedTestDispatcher()) {
        val client = OutboxClient()
        val vm = ThreadViewModel(key, client, backgroundScope, resolveComposerText = { it.resolve(resources) })
        fun notice(): String? { runCurrent(); return vm.uiState.value.feedbackMessage }
        fun send(id: String) { vm.updateDraftText(id); vm.sendMessage(); runCurrent() }

        val notices = mutableListOf<String?>()
        backgroundScope.launch { vm.uiState.collect { notices += it.feedbackMessage } }
        send("one")
        assertNull("Its own row tells the person that it waits", notice())
        client.update { list -> list.map { it.copy(status = OutboxStatus.SENDING) } }
        client.deliver("one")
        assertNull("Delivered", notice())

        send("two")
        send("three")
        client.deliver("two")
        assertNull(notice())
        client.deliver("three")
        assertNull(notice())
        assertEquals("No notice came up in between either", emptyList<String>(), notices.filterNotNull())

        client.showsRows = false
        send("hidden")
        assertNotNull("Without a row the notice tells the person", notice())
        client.update { it + OutboxMessageItem(id = "hidden", threadId = key, text = "hidden", status = OutboxStatus.QUEUED) }
        assertNull("The row takes over", notice())
        client.deliver("hidden")
        client.showsRows = true

        send("four")
        vm.showFeedback("Something else")
        client.deliver("four")
        assertEquals("Another notice stays", "Something else", notice())

        send("refused")
        client.update { list -> list.map { it.copy(status = OutboxStatus.FAILED, errorReason = "No") } }
        assertNull("It no longer waits, and its row says why", notice())

        client.update { listOf(OutboxMessageItem(id = "five", threadId = key, text = "five", status = OutboxStatus.QUEUED)) }
        vm.retryOutbox("five")
        assertNull("A retried message has its row as well", notice())
        client.deliver("five")
        assertNull(notice())
        assertEquals("Observing a thread again would mark it as the one on screen", 1, client.observed)
    }

    @Test
    fun theOfflineNoticeGoesWithTheRealOutbox() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val thread = HostScopedThreadId.format(HUB, "thr-1")
        client.observeThread(thread)
        client.runtime.threadFlows.getValue(thread).value = snapshot().copy(threadId = thread)
        val socket = bridge.openedManagedSockets.last { it.first == HUB }.second.socketId
        bridge.emitChange(NativeClientChange(revision = 11, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = HUB, socketId = socket, attachmentEpoch = 1, connected = false))
        runCurrent()
        val vm = ThreadViewModel(thread, client, backgroundScope, resolveComposerText = { it.resolve(resources) })
        vm.updateDraftText("From the plane")
        vm.sendMessage()
        runCurrent()
        assertEquals("Its row says that it waits", 1, vm.uiState.value.outbox.size)
        assertNull("Nothing says it a second time", vm.uiState.value.feedbackMessage)
        val entry = bridge.listOutboxEntries(null).single()
        bridge.ackOutboxDelivered(entry.clientRequestId, 1L)
        client.runtime.refreshOutboxSnapshots()
        runCurrent()
        assertNull("Acknowledged", vm.uiState.value.feedbackMessage)
    }

    // ---- UX-07 ----

    private val question = UserInputQuestion("q", "", "크기는?", listOf(UserInputOption("작게", null)))

    @Composable
    private fun Card(collapsed: Boolean, questions: Int = 2, canOperate: Boolean = true, capability: RequestResponseCapability = RequestResponseCapability.LIVE) = ThreadPendingQuestionCard(
        request = PendingUserInput("r", List(questions) { question.copy(id = "q$it") }, dismissible = true, responseCapability = capability),
        drafts = ThreadQuestionDraftView({ emptyList() }, { "" }), canSubmit = true, canOperateThread = canOperate, responding = false, collapsed = collapsed, maxHeight = 800.dp,
        onToggleCollapsed = {}, onSelectOption = { _, _ -> }, onChangeCustomAnswer = { _, _ -> }, onSubmit = {}, onDismiss = {}, onStop = {},
    )

    private val english = Regex("[A-Za-z]{3,}")

    private fun Beta22TestScreen.assertNoEnglish() {
        val left = labels().filter(english::containsMatchIn)
        assertTrue("Still English: $left", left.isEmpty())
    }

    @Test
    @Config(qualifiers = "ko-rKR-$PHONE")
    fun ux07_theQuestionCardIsTranslated() {
        screen({ Card(collapsed = true) }) { assertNoEnglish(); assertTrue("${labels()}", labels().any { "2" in it }) }
        screen({ Card(collapsed = false) }) { assertNoEnglish() }
        screen({ Card(collapsed = false, canOperate = false, capability = RequestResponseCapability.NOT_RESUMABLE) }) { assertNoEnglish() }
    }

    @Test
    @Config(qualifiers = "ko-rKR-$PHONE")
    fun ux07_theMessageRowsAreTranslated() {
        val footer = ThreadUserMessageFooter(
            intentBadge = "Steer · waiting to be read", pending = true, onRetry = {}, onEditPending = {}, onPromoteToSteer = {}, onMoveQueuedUp = {}, onMoveQueuedDown = {}, onCancelQueued = {},
        )
        bubble("안녕", footer, onOpenActions = {}) { assertNoEnglish() }
        bubble("안녕", footer.copy(intentBadge = "Steer", pending = false)) { assertNoEnglish() }
        val scope = RichContentScope(PreviewGoatCoreClient(), "env", "thr", "")
        screen({
            ProvideRichContent(scope) {
                ThreadAssistantMessageRow(message("네", ThreadMessageKind.ASSISTANT), null, ThreadAssistantFooter({}, {}, {}), emptyList(), onOpenActions = {})
            }
        }) { assertNoEnglish() }
    }

    @Test
    @Config(qualifiers = "ko-rKR-$PHONE")
    fun ux07_theRowsOfATurnAreTranslated() {
        val diff = ThreadFeedCheckpoint("r", fileCount = 2, additions = 3, deletions = 1)
        screen({
            Column {
                StandingInstructionsRow(StandingInstructionsBlock("짧게", "1"))
                SessionClearedDividerRow("session_cleared:user_clear:1")
                SessionClearedDividerRow("session_cleared:bot_session_reset:1")
                TurnDiffStat(diff, onOpenTurnDiff = {})
                ThreadRunFoldRowWithDiff("작업", false, diff, false, null, {}, {}, onRevert = {})
                CollapsibleUserMessageBody("m", Color.Black) { Box(Modifier.height(900.dp)) }
                TurnThreadCards(listOf(TurnThreadCreatedTarget("i", "r", "thr_x")), "env-hub", MutableStateFlow(PreviewGoatCoreClient().workspace.value), {})
            }
        }) { assertNoEnglish() }
    }

    @Test
    fun ux07_englishStaysAsItWas() {
        screen({ Card(collapsed = true, questions = 1) }) { assertTrue(has("User input needed")); assertTrue(has("1 question")) }
        screen({ Card(collapsed = false) }) {
            for (label in listOf("Fill in the pending answers", "Submit answers", "Or type a custom answer", "Dismiss without answering", "Stop")) assertTrue("$label in ${labels()}", has(label))
        }
        bubble("Hi", ThreadUserMessageFooter("Steer · waiting to be read", true)) { assertTrue(has("Steer · waiting to be read")); assertTrue(has("Pending")); assertTrue(has("Copy message")) }
    }

    @Test
    fun ux07_everyLocaleHasEveryString() {
        fun read(dir: String): Map<String, String> {
            val root = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File(res, "$dir/strings_b23_threads.xml")).documentElement
            val found = LinkedHashMap<String, String>()
            fun add(name: String, value: String) { assertNull("$dir repeats $name", found.put(name, value)); assertTrue("$dir $name is blank", value.isNotBlank()) }
            for (i in 0 until root.childNodes.length) {
                val node = root.childNodes.item(i) as? Element ?: continue
                val name = node.getAttribute("name")
                assertTrue(name, name.startsWith("b23t_"))
                if (node.tagName == "plurals") {
                    val items = node.getElementsByTagName("item")
                    assertTrue("$dir $name has no 'other'", (0 until items.length).any { (items.item(it) as Element).getAttribute("quantity") == "other" })
                    add(name, (0 until items.length).map { items.item(it).textContent }.last())
                } else {
                    add(name, node.textContent)
                }
            }
            return found
        }
        val arguments = Regex("""%\d+\${'$'}[sd]""")
        val base = read("values")
        assertTrue(base.isNotEmpty())
        for (locale in listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh")) {
            val translated = read("values-$locale")
            assertEquals(locale, base.keys, translated.keys)
            for ((name, text) in base) {
                assertEquals("$locale $name", arguments.findAll(text).map { it.value }.sorted().toList(), arguments.findAll(translated.getValue(name)).map { it.value }.sorted().toList())
                assertFalse("$locale $name has an unescaped apostrophe", Regex("""(?<!\\)'""").containsMatchIn(translated.getValue(name)))
            }
            val same = base.keys.filter { base[it] == translated[it] }
            assertTrue("$locale is still English for $same", same.size <= 2)
        }
    }

    // ---- UX-13 ----

    private fun child(preview: String, running: Boolean = false) = ThreadSummary(
        id = HostScopedThreadId.format("env-hub", "thr_child"), title = "Worker", projectName = "goat", environmentName = "Hub", updatedRelativeLabel = "1m",
        environmentId = "env-hub", updatedEpochMs = 5L, lastMessagePreview = preview, isRunning = running,
    )

    private val silent = listOf(
        "NO_REPLY", " NO_REPLY ", "[SILENT]", "```\nNO_REPLY\n```",
        "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH]\n</USER_REQUEST>",
    )

    @Test
    fun ux13_childCardsNeverPreviewNoReply() {
        val workspace = PreviewGoatCoreClient().workspace.value
        fun excerpt(preview: String) = resolveTurnThreadCardPresentation(
            TurnThreadCardTarget("thr_child"), workspace.copy(threads = listOf(child(preview))), emptyMap(), "env-hub",
        ).detailExcerpt
        fun sheetDetail(preview: String): String? {
            val running = child(preview, running = true)
            val metadata = mapOf(running.id to ThreadListItemMetadata(
                threadId = running.id, environmentId = "env-hub", launchedByThreadId = "thr_root", launchedByEnvironmentId = "env-hub",
                launchedByKind = "delegate", launchedByVia = "delegate_task", status = ThreadListStatus.WORKING,
            ))
            val sections = projectThreadAgentsSheetSections(GoatThreadRef("env-hub", "thr_root"), null, workspace.copy(threads = listOf(running)), metadata)
            assertEquals(ThreadChildKind.SUBAGENT, sections.subagents.single().childKind)
            return sections.subagents.single().detail
        }
        for (raw in silent) {
            for (text in listOf(raw, LiveGoatCoreClientProjections.plainLine(raw))) {
                assertNull("Card: <$text>", excerpt(text))
                assertNull("Agents sheet: <$text>", sheetDetail(text))
            }
        }
        for (text in listOf("Done, all tests pass", "NO_REPLY is what the bot says when it has nothing to add")) {
            assertEquals(text, excerpt(text))
            assertEquals(text, sheetDetail(text))
        }
    }

    @Test
    fun ux13_theCardUnderAReplySaysStartedInstead() {
        val target = TurnThreadCreatedTarget("i1", "r1", "thr_child", title = "Worker")
        val flow = MutableStateFlow(PreviewGoatCoreClient().workspace.value.copy(threads = listOf(child("NO_REPLY"))))
        screen({ TurnThreadCards(listOf(target), "env-hub", flow, {}) }) {
            assertTrue("${texts()}", has("Worker"))
            assertFalse("${texts()}", has("NO_REPLY"))
            assertTrue("${texts()}", has("Started in this turn"))
        }
    }

    // ---- UX-14 ----

    @Test
    fun ux14_noTextIsSmallerThanTwelve() {
        fun Beta22TestScreen.check() = texts().distinct().filter { it.isNotBlank() }.forEach { assertTrue("$it is ${fontSize(it)}", fontSize(it) >= 12f) }
        bubble("$everything\n\n```\ncode\n```", ThreadUserMessageFooter("Steer", true, waitReason = "Waiting", onRetry = {})) { check() }
        screen({ Card(collapsed = false, canOperate = false) }) { check() }
        screen({ Card(collapsed = true) }) { check() }
    }
}
