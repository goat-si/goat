package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotMessageActionsResolver
import si.goat.mobile.features.bots.chat.GoatBotProseRow
import si.goat.mobile.features.bots.chat.GoatBotUserBubble
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadMessageActionsResolver
import si.goat.mobile.features.threads.detail.dismissKeyboardOnTouch

/**
 * AND-B33-L2: a long press on the words of a message selects them in place, as in any Android app, and the actions of a message are in
 * the "..." menu under it. Real touches, in a thread and in Bot Chat.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi", shadows = [Beta33NoMagnifier::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta33InlineSelectionTest {
    private val copied = mutableListOf<String>()
    /** The words selected for each quote. Null is a quote of the whole message. */
    private val quoted = mutableListOf<String?>()
    private val opened = mutableListOf<String>()

    private fun item(id: String, kind: ThreadMessageKind, body: String, at: Long, streaming: Boolean = false) =
        ThreadFeedItem(id, kind, "", body, "9:41", runId = "run-1", createdAtEpochMs = at, isStreaming = streaming)

    private fun reply(body: String, streaming: Boolean = false) = item("reply", ThreadMessageKind.ASSISTANT, body, 2_000, streaming)
    private fun prompt(body: String) = item("prompt", ThreadMessageKind.USER, body, 1_000)

    private fun rows(vararg items: ThreadFeedItem): List<ThreadFeedRow> =
        ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(null, items.toList().asReversed(), false), ThreadFeedDisclosure())

    /** A finished reply of a turn that goes on: it is not the last reply, so it has no footer. */
    private fun middleOfATurn(): List<ThreadFeedRow> =
        rows(prompt("Go"), reply(WORDS)).map { if (it is ThreadFeedRow.Message && it.message.item.id == "reply") it.copy(showsAssistantMeta = false) else it }

    private val actions = ThreadFeedActions(
        onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = { copied += it }, onRetryLoad = null,
        onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null, onQuoteReply = { _, _, selected -> quoted += selected },
    )

    @Composable
    private fun Feed(rows: List<ThreadFeedRow>) = ThreadFeedList(
        rows = rows, presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
        streamingState = mutableStateOf(""), actions = actions, hasFloatingChips = false,
    )

    private fun screen(content: @Composable () -> Unit, verify: Beta33TouchScreen.() -> Unit) {
        val screen = Beta33TouchScreen(onOpenWebLink = { opened += it; true }, content = content)
        try { screen.verify() } finally { screen.close() }
    }

    private fun feed(vararg items: ThreadFeedItem, verify: Beta33TouchScreen.() -> Unit) = rows(*items).let { rows -> screen({ Feed(rows) }, verify) }

    @Composable
    private fun BotReply(text: String, streaming: Boolean = false, tone: GoatBotBotTone = GoatBotBotTone.REPLY) = GoatBotProseRow(
        text = text, botName = "GOAT", tone = tone, proactive = false, position = GoatBotGroupPosition.SINGLE, createdAtMillis = 1_000L,
        isStreaming = streaming, entryId = "b1", canQuote = true, onQuote = { quoted += it }, onCopyFeedback = {}, onActionError = {},
    )

    @Composable
    private fun BotPrompt(text: String, delivery: GoatBotDelivery = GoatBotDelivery.SENT) = GoatBotUserBubble(
        entry = GoatBotEntry.User("u1", text, 1L, delivery), botName = "GOAT", showReceipt = true, canQuote = true, onQuote = { quoted += it },
        onRetry = {}, onEdit = {}, onDiscard = {},
    )

    /** A list that ends at its newest message, as the one of Bot Chat does. */
    @Composable
    private fun Chat(message: @Composable () -> Unit) =
        LazyColumn(Modifier.fillMaxSize().dismissKeyboardOnTouch(), contentPadding = PaddingValues(16.dp), reverseLayout = true) { item { message() } }

    /** A feed between a header and a composer that has the focus. As with the real ones, the focus and the keyboard change both heights. */
    @Composable
    private fun WhileWriting(feed: @Composable () -> Unit) {
        var writes by remember { mutableStateOf(false) }
        val field = remember { FocusRequester() }
        Column(Modifier.fillMaxSize()) {
            BasicText("Header", Modifier.height(if (writes) 48.dp else 64.dp))
            Box(Modifier.weight(1f)) { feed() }
            BasicTextField("Draft", {}, Modifier.height(if (writes) 380.dp else 80.dp).focusRequester(field).onFocusChanged { writes = it.isFocused })
        }
        LaunchedEffect(Unit) { field.requestFocus() }
    }

    /** Every place where somebody reads a message. */
    private val messages: Map<String, @Composable () -> Unit> = mapOf(
        "thread reply" to { Feed(rows(prompt("Go"), reply(WORDS))) },
        "thread prompt" to { Feed(rows(prompt(WORDS), reply("Done"))) },
        "bot reply" to { BotReply(WORDS) },
        "failed bot reply" to { BotReply(WORDS, tone = GoatBotBotTone.FAILURE) },
        "bot prompt" to { BotPrompt(WORDS) },
    )

    private fun Beta33TouchScreen.assertNoMenu(about: String) {
        for (action in listOf("Copy Markdown", "Select text", "Quote reply", "Share")) assertFalse("$about opened a menu: ${texts()}", has(action))
    }

    // ---- Selecting ----

    @Test
    fun aLongPressSelectsTheWordUnderTheFingerAndOpensNoMenu() {
        for ((name, message) in messages) screen(message) {
            longPress(placeOf("bravo"))
            assertNoMenu(name)
            assertEquals("$name: the two handles", 2, handles())
            toolbarClick("Copy")
            assertEquals(name, "bravo", clipboard())
            assertEquals("$name: copying ends the selection", 0, handles())
        }
    }

    @Test
    fun dragOnAfterTheLongPressSelectsMoreWords() {
        for ((name, message) in messages) screen(message) {
            down(placeOf("bravo"))
            hold()
            moveTo(placeOf("delta"))
            up()
            assertEquals("$name: the two handles", 2, handles())
            toolbarClick("Copy")
            assertEquals(name, "bravo charlie delta", clipboard())
        }
    }

    @Test
    fun scrollingTheFeedKeepsTheSelection() {
        val long = (1..60).joinToString("\n\n") { "Paragraph $it of a long reply" }
        feed(prompt("Go"), reply(long)) {
            val word = "Paragraph 58"
            val before = placeOf(word).y
            longPress(placeOf(word) - Offset(20 * density, 0f))
            assertEquals(2, handles())
            down(placeOf("Paragraph 52"))
            moveTo(placeOf("Paragraph 52") + Offset(0f, 60 * density))
            up()
            assertTrue("the feed scrolled: $before, ${placeOf(word).y}", placeOf(word).y > before + 20 * density)
            assertEquals("the words stay selected", 2, handles())
            toolbarClick("Copy")
            assertEquals("Paragraph", clipboard())
        }
    }

    /** A press gives the message the focus, and Compose scrolls to show what gets the focus. The words must stay under the finger. */
    @Test
    fun aPressInALongMessageMovesNothingUnderTheFinger() {
        val long = (1..60).joinToString("\n\n") { "Paragraph $it of a long reply" }
        val shown = mapOf<String, @Composable () -> Unit>(
            "thread reply" to { Feed(rows(prompt("Go"), reply(long))) },
            "bot reply" to { Chat { BotReply(long) } },
            "bot prompt" to { Chat { BotPrompt(long) } },
        )
        for ((name, message) in shown) screen(message) {
            val word = "Paragraph 58"
            val before = placeOf(word)
            down(before - Offset(20 * density, 0f))
            hold()
            assertEquals("$name: nothing moved while the finger was down", before, placeOf(word))
            moveTo(placeOf("58 of"))
            up()
            assertEquals("$name: nothing moved afterwards", before, placeOf(word))
            toolbarClick("Copy")
            assertEquals(name, word, clipboard())
        }
    }

    /** The keyboard closes when words are selected. The words must stay under the finger, which can still move on to more of them. */
    @Test
    fun selectingWhileWritingKeepsTheWordsUnderTheFinger() {
        val long = (1..60).joinToString("\n\n") { "Paragraph $it of a long reply" }
        val shown = mapOf<String, @Composable () -> Unit>(
            "thread" to { WhileWriting { Feed(rows(prompt("Go"), reply(long))) } },
            "bot chat" to { WhileWriting { Chat { BotReply(long) } } },
        )
        for ((name, message) in shown) screen(message) {
            settle(20)
            val before = placeOf("Paragraph 57")
            down(before - Offset(20 * density, 0f))
            hold()
            assertEquals("$name: the words stay under the finger", before, placeOf("Paragraph 57"))
            moveTo(placeOf("58 of"))
            up()
            settle(30)
            assertTrue("$name: the feed takes the room of the keyboard: $before, ${placeOf("Paragraph 57")}", placeOf("Paragraph 57").y > before.y + 200 * density)
            assertEquals("$name: the two handles", 2, handles())
            toolbarClick("Copy")
            assertEquals(name, "Paragraph 57 of a long reply\n\nParagraph 58", clipboard())
        }
    }

    @Test
    fun aTapBesideTheWordsEndsTheSelection() = feed(prompt("Go"), reply(WORDS)) {
        longPress(placeOf("bravo"))
        assertEquals(2, handles())
        tap(Offset(200 * density, 100 * density))
        assertEquals(0, handles())
    }

    @Test
    fun wordsOfSeveralParagraphsAreCopiedOnLinesOfTheirOwn() = feed(prompt("Go"), reply("Alpha bravo\n\n- charlie one\n- charlie two\n\nDelta echo")) {
        longPress(placeOf("bravo"))
        toolbarClick("Select all")
        toolbarClick("Copy")
        assertEquals("Alpha bravo\n\n• charlie one\n• charlie two\n\nDelta echo", clipboard())
    }

    private fun wholeCopyOf(markdown: String, press: String): String? {
        var copied: String? = null
        feed(prompt("Go"), reply(markdown)) {
            longPress(placeOf(press))
            toolbarClick("Select all")
            assertFalse("Everything is selected already: ${toolbarItems()}", "Select all" in toolbarItems())
            toolbarClick("Copy")
            copied = clipboard()
        }
        return copied
    }

    @Test
    fun tablesListsAndTitlesAreCopiedAsTheyAreRead() {
        val wrapped = "a cell with so many words that it needs several lines in the narrow column of a phone"
        assertEquals(
            "a table",
            "Before\n\nName\tNote\tEnd\none\t$wrapped\tx\n\t\ty\n\nAfter",
            wholeCopyOf("Before\n\n| Name | Note | End |\n|---|---|---|\n| one | $wrapped | x |\n| | | y |\n\nAfter", "Before"),
        )
        assertEquals(
            "a table without a name for its first column", "Before\n\n\tiOS\tAndroid\nSpeed\t1\t2",
            wholeCopyOf("Before\n\n| | iOS | Android |\n|---|---|---|\n| Speed | 1 | 2 |", "Before"),
        )
        assertEquals("a list with a heading", "• Title\n• second", wholeCopyOf("- # Title\n- second", "second"))
        assertEquals("a nested list", "1. first\n  ◦ inner\n2. second", wholeCopyOf("1. first\n   - inner\n2. second", "second"))
        assertEquals("tasks", "☑ done\n☐ open", wholeCopyOf("- [x] done\n- [ ] open", "done"))
        assertEquals("an alert", "Before\n\nNote\n\nInside", wholeCopyOf("Before\n\n> [!NOTE]\n> Inside", "Before"))
        assertEquals("a fold", "Before\n\nMore\n\nInside", wholeCopyOf("Before\n\n<details open><summary>More</summary>\n\nInside\n\n</details>", "Before"))
        assertEquals("code without its language", "Before\n\nval a = 1", wholeCopyOf("Before\n\n```kotlin\nval a = 1\n```", "Before"))
    }

    @Test
    fun aWordOfAListItemIsCopiedWithoutItsBullet() = feed(prompt("Go"), reply("- alpha bravo\n- charlie")) {
        longPress(placeOf("bravo"))
        toolbarClick("Copy")
        assertEquals("bravo", clipboard())
        longPress(placeOf("charlie"))
        toolbarClick("Copy")
        assertEquals("Also when it is the whole item", "charlie", clipboard())
    }

    @Test
    fun aMarkIsSelectedWithoutItsSyntax() {
        for (message in listOf<@Composable () -> Unit>({ Feed(rows(prompt("Go"), reply(MARKED))) }, { BotReply(MARKED) })) screen(message) {
            longPress(placeOf("careful"))
            toolbarClick("Select all")
            toolbarClick("Copy")
            assertEquals("Be careful now", clipboard())
        }
    }

    // ---- Links ----

    @Test
    fun aTapOpensALinkAndALongPressSelectsIt() {
        val linked = "Alpha bravo [charlie](https://example.com/a) delta"
        val shown: Map<String, @Composable () -> Unit> = mapOf("thread reply" to { Feed(rows(prompt("Go"), reply(linked))) }, "bot reply" to { BotReply(linked) })
        for ((name, message) in shown) screen(message) {
            opened.clear()
            tap(placeOf("charlie"))
            assertEquals(name, listOf("https://example.com/a"), opened)
            opened.clear()
            longPress(placeOf("charlie"))
            assertEquals("$name: a long press opens nothing", emptyList<String>(), opened)
            assertEquals("$name: it selects", 2, handles())
            tap(Offset(200 * density, 600 * density))
            tap(placeOf("charlie"))
            assertEquals("$name: the link still opens afterwards", listOf("https://example.com/a"), opened)
        }
    }

    // ---- Quote reply ----

    @Test
    fun quoteReplyOverASelectionTakesExactlyTheseWords() {
        for ((name, message) in messages) screen(message) {
            quoted.clear()
            down(placeOf("bravo"))
            hold()
            moveTo(placeOf("charlie"))
            up()
            toolbarClick("Quote reply")
            assertEquals(name, listOf("bravo charlie"), quoted)
            assertEquals("$name: the selection ends", 0, handles())
        }
    }

    @Test
    fun nothingIsQuotedFromAReplyThatIsStillWritten() = screen({ BotReply(WORDS, streaming = true) }) {
        longPress(placeOf("bravo"))
        assertEquals(2, handles())
        assertFalse("${toolbarItems()}", "Quote reply" in toolbarItems())
        assertTrue("${toolbarItems()}", "Copy" in toolbarItems())
    }

    @Test
    fun theMenuQuotesTheWholeMessage() {
        val long = "word ".repeat(200).trim()
        for (message in listOf<@Composable () -> Unit>({ Feed(rows(prompt("Go"), reply(long))) }, { BotReply(long) })) screen(message) {
            quoted.clear()
            click(MORE)
            click("Quote reply")
            assertEquals(listOf<String?>(null), quoted)
        }
    }

    // ---- The menu under a message ----

    @Test
    fun theActionsAreInAMenuUnderEachMessage() {
        for ((name, message) in messages) screen(message) {
            assertNoMenu(name)
            assertEquals("$name: one button for each message", if (name.startsWith("thread")) 2 else 1, count(MORE))
            val (width, height) = touchSizeOf(MORE)
            assertTrue("$name: $width x $height", width >= 48f && height >= 48f)
            click(MORE)
            for (action in listOf("Copy", "Select text", "Share", "Quote reply")) assertTrue("$name has $action: ${texts()}", has(action))
            val row = boundsOf("Select text")
            assertTrue("$name: a menu and not a sheet over the screen: $row", row.width < 300f)
            click("Quote reply")
            assertFalse("$name: the menu closes", has("Select text"))
        }
    }

    @Test
    fun aReplyInTheMiddleOfATurnHasNoMenuButtonAndKeepsItsSelection() {
        screen({ Feed(middleOfATurn()) }) {
            assertFalse("no footer of a whole turn", has("Copy response"))
            assertEquals("only the prompt has a menu button: ${descriptions()}", 1, count(MORE))
            longPress(placeOf("bravo"))
            assertEquals("the two handles", 2, handles())
            assertTrue("${toolbarItems()}", listOf("Copy", "Quote reply", MORE).all { it in toolbarItems() })
            toolbarClick("Quote reply")
            assertEquals(listOf<String?>("bravo"), quoted)
        }
        screen({ Feed(middleOfATurn()) }) {
            longPress(placeOf("bravo"))
            toolbarClick("Copy")
            assertEquals("bravo", clipboard())
        }
        // Without a "..." the toolbar over the words and TalkBack open the actions of the whole message.
        screen({ Feed(middleOfATurn()) }) {
            longPress(placeOf("bravo"))
            toolbarClick(MORE)
            for (action in listOf("Copy", "Select text", "Share", "Quote reply")) assertTrue("$action in ${texts()}", has(action))
        }
        screen({ Feed(middleOfATurn()) }) {
            assertEquals(listOf(MORE), spokenActions(WORDS))
            speakAction(WORDS, MORE)
            click("Quote reply")
            assertEquals(listOf<String?>(null), quoted.takeLast(1))
        }
        feed(prompt("Go"), reply(WORDS, streaming = true)) { assertEquals("only the prompt", 1, count(MORE)) }
    }

    @Test
    fun aSystemMessageInTheMiddleOfATurnHasNoMenuButton() {
        // The feed folds a note of a settled turn into its work log. Shown on its own, it is drawn like a reply without a footer.
        val middle = middleOfATurn().map { row ->
            if (row is ThreadFeedRow.Message && row.message.item.id == "reply") {
                row.copy(message = row.message.copy(item = row.message.item.copy(kind = ThreadMessageKind.SYSTEM, body = "Context was compacted")))
            } else {
                row
            }
        }
        screen({ Feed(middle) }) {
            assertTrue("${texts()}", has("Context was compacted"))
            assertEquals("only the prompt has a menu button: ${descriptions()}", 1, count(MORE))
            assertEquals(listOf(MORE), spokenActions("Context was compacted"))
        }
    }

    @Test
    fun theLastReplyOfATurnKeepsItsWholeFooter() {
        val forked = mutableListOf<String>()
        val withFork = actions.copy(onFork = { forked += it })
        screen({
            ThreadFeedList(
                rows = rows(prompt("Go"), reply(WORDS)), presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
                streamingState = mutableStateOf(""), actions = withFork, hasFloatingChips = false,
            )
        }) {
            for (label in listOf("Copy response", "Fork")) assertTrue("$label in ${descriptions()}", has(label))
            assertEquals("the prompt and the last reply", 2, count(MORE))
            assertTrue("the time of the reply: ${texts()}", has("9:41"))
            assertEquals("the footer has the actions", emptyList<String>(), spokenActions(WORDS))
            click("Fork")
            assertEquals(listOf("run-1"), forked)
            click("Copy response")
            assertEquals(listOf(WORDS), copied)
        }
    }

    @Test
    fun theButtonAnswersAFingerAnywhereInItsFullSize() {
        val last = rows(prompt("Go"), reply(WORDS)).takeLast(1)
        val shown = mapOf<String, @Composable () -> Unit>("last reply of a turn" to { Feed(last) }, "bot reply" to { Chat { BotReply(WORDS) } }, "bot prompt" to { Chat { BotPrompt(WORDS) } })
        for ((name, message) in shown) for ((dx, dy) in listOf(-23f to 0f, 23f to 0f, 0f to -23f, 0f to 23f, -21f to -21f, 21f to 21f)) screen(message) {
            tap(boundsOf(MORE).center.let { Offset((it.x + dx) * density, (it.y + dy) * density) })
            assertTrue("$name at $dx, $dy dp from the middle: ${texts()}", has("Select text"))
        }
    }

    @Test
    fun aMenuDoesNotOpenAgainWhenItsMessageComesBack() {
        val all = rows(prompt("Go"), reply(WORDS))
        val shown = mutableStateOf(all)
        screen({ Feed(shown.value) }) {
            click(MORE)
            assertTrue(has("Select text"))
            shown.value = all.filterNot { it is ThreadFeedRow.Message }
            settle()
            assertFalse(has("Select text"))
            shown.value = all
            settle()
            assertTrue("The messages are back", has(MORE))
            assertFalse("and no menu is", has("Select text"))
        }
    }

    @Test
    fun thePromptLinkLeavesTheNamesOfSecretsOut() = feed(prompt("Deploy it [secret:PROD_TOKEN]")) {
        click(MORE)
        click("Copy prompt link")
        assertTrue("$copied", copied.single().endsWith("new?prompt=Deploy%20it"))
    }

    @Test
    fun theCopyButtonOfAPromptLeavesTheMarkSyntaxOut() = feed(prompt(MARKED)) {
        click("Copy message")
        assertEquals(listOf("Be careful now"), copied)
    }

    @Test
    fun thePromptLinkIsInTheMenuAndKeepsTheMessageAsItWasWritten() = feed(prompt(MARKED)) {
        click(MORE)
        click("Copy prompt link")
        assertTrue("$copied", copied.single().endsWith("new?prompt=" + java.net.URLEncoder.encode(MARKED, "UTF-8").replace("+", "%20")))
    }

    @Test
    fun aSentAndAWaitingBotMessageKeepTheirDeliveryLine() {
        screen({ Column { BotPrompt(WORDS) } }) { assertTrue("${texts()}", has("Sent")) }
        screen({ Column { BotPrompt(WORDS, GoatBotDelivery.QUEUED) } }) {
            click(MORE)
            assertTrue("${texts()}", has("Cancel queued message"))
        }
    }

    private companion object {
        const val WORDS = "Alpha bravo charlie delta echo"
        const val MARKED = "Be :mark[careful]{tone=warn} now"
        const val MORE = "Message actions"
    }
}
