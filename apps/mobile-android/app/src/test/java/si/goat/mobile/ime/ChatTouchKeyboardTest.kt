package si.goat.mobile.ime

import android.app.Application
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.Beta33NoMagnifier
import si.goat.mobile.Beta33TouchScreen
import si.goat.mobile.designsystem.components.dismissKeyboardOnChatTouch
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotProseRow
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.dismissKeyboardOnTouch

/**
 * P0-22: a feed drops the keyboard for a tap or a drag over its messages. A touch that a control in the feed takes (an inline
 * answer field, a button) belongs to that control: the feed leaves the focus alone, so a Korean syllable that is still being
 * composed in an inline answer stays open, and the composer keeps the keyboard. Real touches through the window, with the two
 * modifiers Bot Chat puts on its transcript (GoatBotChatTranscript.kt) and the one a thread feed uses (ThreadFeedList.kt).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi", shadows = [Beta33NoMagnifier::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ChatTouchKeyboardTest {
    private var answer by mutableStateOf(TextFieldValue(""))
    private var answerFocused = false
    private var composerFocused = false
    private var sent by mutableIntStateOf(0)

    /** A transcript with words, an inline answer and its button, above a composer, as Bot Chat lays them out. */
    @Composable
    private fun Chat(feed: @Composable () -> Modifier) {
        Column(Modifier.fillMaxSize()) {
            LazyColumn(Modifier.weight(1f).fillMaxWidth().then(feed()), reverseLayout = true) {
                item {
                    BasicTextField(
                        value = answer,
                        onValueChange = { answer = it },
                        modifier = Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 16.dp)
                            .semantics { contentDescription = "Answer" }
                            .onFocusChanged { answerFocused = it.isFocused },
                    )
                }
                item {
                    Box(Modifier.padding(16.dp).size(160.dp, 48.dp).clickable { sent++ }.semantics { contentDescription = "Send answer" })
                }
                items(30) { index -> BasicText("Words of reply $index", Modifier.fillMaxWidth().padding(16.dp)) }
            }
            BasicTextField(
                value = "Draft",
                onValueChange = {},
                modifier = Modifier.fillMaxWidth().height(56.dp).semantics { contentDescription = "Composer" }
                    .onFocusChanged { composerFocused = it.isFocused },
            )
        }
    }

    private val feeds: Map<String, @Composable () -> Modifier> = mapOf(
        "bot chat" to { Modifier.dismissKeyboardOnTouch().dismissKeyboardOnChatTouch() },
        "thread" to { Modifier.dismissKeyboardOnTouch() },
    )

    private fun each(verify: Beta33TouchScreen.(String) -> Unit) {
        for ((name, feed) in feeds) {
            answer = TextFieldValue("")
            answerFocused = false
            composerFocused = false
            sent = 0
            val screen = Beta33TouchScreen { Chat(feed) }
            try { screen.verify(name) } finally { screen.close() }
        }
    }

    private fun Beta33TouchScreen.center(label: String): Offset = boundsOf(label).center * density

    /** The connection the keyboard writes through, as the system asks the focused view for it. */
    private fun Beta33TouchScreen.inputConnection(): InputConnection {
        fun composeView(view: View): View? = when {
            view is ViewRootForTest -> view.view
            view is ViewGroup -> (0 until view.childCount).firstNotNullOfOrNull { composeView(view.getChildAt(it)) }
            else -> null
        }
        val view = checkNotNull(composeView(activity.window.decorView)) { "no Compose view" }
        return checkNotNull(view.onCreateInputConnection(EditorInfo())) { "no input connection: nothing has the keyboard" }
    }

    @Test
    fun aTapInTheInlineAnswerKeepsItsKoreanSyllableOpen() = each { name ->
        tap(center("Answer"))
        assertTrue("$name: the answer has the focus", answerFocused)
        val keyboard = inputConnection()
        keyboard.setComposingText("하", 1)
        settle()
        assertEquals(name, "하", answer.text)
        assertEquals("$name: 하 is being composed", androidx.compose.ui.text.TextRange(0, 1), answer.composition)
        // The person taps where the cursor goes and goes on typing: the keyboard turns 하 into 한 in the same syllable.
        tap(center("Answer"))
        assertEquals("$name: the tap leaves the syllable open", androidx.compose.ui.text.TextRange(0, 1), answer.composition)
        keyboard.setComposingText("한", 1)
        settle()
        assertTrue("$name: the answer keeps the focus", answerFocused)
        assertEquals("$name: the syllable stays open", "한", answer.text)
    }

    @Test
    fun aTapOnAButtonInTheFeedLeavesTheComposerItsKeyboard() = each { name ->
        tap(center("Composer"))
        assertTrue("$name: the composer has the focus", composerFocused)
        tap(center("Send answer"))
        assertEquals("$name: the button answered", 1, sent)
        assertTrue("$name: the composer keeps the focus", composerFocused)
    }

    @Test
    fun aTapOnTheWordsClosesTheKeyboard() = each { name ->
        tap(center("Composer"))
        assertTrue("$name: the composer has the focus", composerFocused)
        tap(placeOf("Words of reply 2"))
        assertFalse("$name: the composer let go", composerFocused)
    }

    @Test
    fun aDragOverTheFeedClosesTheKeyboard() = each { name ->
        tap(center("Composer"))
        assertTrue("$name: the composer has the focus", composerFocused)
        val from = placeOf("Words of reply 4")
        down(from)
        moveTo(from + Offset(0f, 200 * density))
        up()
        assertFalse("$name: the composer let go", composerFocused)
    }

    /** The rows of a real thread and of Bot Chat answer a long press with selection; their words are still the chat. */
    @Test
    fun aTapOnTheWordsOfARealMessageClosesTheKeyboard() {
        val words = "Alpha bravo charlie delta echo"
        val item = ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "", words, "9:41", runId = "run-1", createdAtEpochMs = 2_000)
        val prompt = ThreadFeedItem("prompt", ThreadMessageKind.USER, "", "Go", "9:41", runId = "run-1", createdAtEpochMs = 1_000)
        val rows = ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(null, listOf(item, prompt), false), ThreadFeedDisclosure())
        val actions = ThreadFeedActions(
            onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
            onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null, onQuoteReply = { _, _, _ -> },
        )
        val shown = mapOf<String, @Composable () -> Unit>(
            "thread reply" to {
                ThreadFeedList(
                    rows = rows, presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
                    streamingState = mutableStateOf(""), actions = actions, hasFloatingChips = false,
                )
            },
            "bot reply" to {
                LazyColumn(Modifier.fillMaxSize().dismissKeyboardOnTouch().dismissKeyboardOnChatTouch(), reverseLayout = true) {
                    item {
                        GoatBotProseRow(
                            text = words, botName = "GOAT", tone = GoatBotBotTone.REPLY, proactive = false, position = GoatBotGroupPosition.SINGLE,
                            createdAtMillis = 1_000L, isStreaming = false, entryId = "b1", canQuote = true, onQuote = {}, onCopyFeedback = {},
                            onActionError = {},
                        )
                    }
                }
            },
        )
        for ((name, message) in shown) {
            composerFocused = false
            val screen = Beta33TouchScreen {
                Column(Modifier.fillMaxSize()) {
                    Box(Modifier.weight(1f).fillMaxWidth()) { message() }
                    BasicTextField(
                        value = "Draft",
                        onValueChange = {},
                        modifier = Modifier.fillMaxWidth().height(56.dp).semantics { contentDescription = "Composer" }
                            .onFocusChanged { composerFocused = it.isFocused },
                    )
                }
            }
            try {
                screen.tap(screen.center("Composer"))
                assertTrue("$name: the composer has the focus", composerFocused)
                screen.tap(screen.placeOf("charlie"))
                assertFalse("$name: the composer let go", composerFocused)
            } finally {
                screen.close()
            }
        }
    }

    @Test
    fun aLongPressAndDragInTheInlineAnswerKeepsItsFocus() = each { name ->
        tap(center("Answer"))
        inputConnection().commitText("hello brave world", 1)
        settle()
        assertTrue("$name: the answer has the focus", answerFocused)
        val start = center("Answer")
        down(start)
        hold()
        moveTo(start + Offset(60 * density, 0f))
        up()
        assertTrue("$name: selecting in the answer keeps its focus", answerFocused)
        assertEquals(name, "hello brave world", answer.text)
    }
}

