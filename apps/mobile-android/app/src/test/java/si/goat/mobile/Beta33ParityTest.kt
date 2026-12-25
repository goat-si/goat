package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.BotText
import si.goat.mobile.features.bots.pool.BotPoolChoice
import si.goat.mobile.features.bots.pool.poolChoiceLabel
import si.goat.mobile.features.inbox.InboxActionState
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQuestionOption
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestBody
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.features.library.memory.MemoryBrowser
import si.goat.mobile.features.library.memory.memoryRootLabel
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.PreviewLibraryStore

/** AND-B33-L5: the smaller differences from iOS. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class Beta33ParityTest {
    private fun shown(content: @Composable () -> Unit, check: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen { GoatNativeTheme { content() } }
        try { screen.check() } finally { screen.close() }
    }

    // MARK: Optional questions

    private val color = InboxQuestion("color", "Which color?", listOf(InboxQuestionOption("Red"), InboxQuestionOption("Blue")), optional = true)
    private val note = InboxQuestion("note", "Anything else?", optional = true)
    private fun ask(vararg questions: InboxQuestion) = InboxQueueItem(
        "q", InboxQueueKind.QUESTION, "env", "mini", "Build", "Two questions", environmentId = "env", requestId = "r", threadId = "t",
        canOperate = true, questions = questions.toList(),
    )

    private fun actions(item: InboxQueueItem): InboxQueueViewModel {
        val client = PreviewGoatCoreClient().apply { setPreviewInboxQueue(InboxQueueSnapshot(listOf(item))) }
        return InboxQueueViewModel(client, MainScope())
    }

    @Test fun nothingAnsweredIsNothingToSend() {
        val item = ask(color, note)
        val model = actions(item)
        assertNull("two optional questions, both left out", model.answers(item))
        model.custom(item, note, "   ")
        assertNull("spaces are no answer", model.answers(item))
        model.select(item, color, "Red")
        assertEquals(mapOf("color" to InboxQuestionAnswer.Single("Red")), model.answers(item))
    }

    @Test fun aRequiredAnswerStillGoesWithoutTheOptionalOne() {
        val item = ask(color.copy(optional = false), note)
        val model = actions(item)
        assertNull(model.answers(item))
        model.select(item, color.copy(optional = false), "Blue")
        assertEquals(mapOf("color" to InboxQuestionAnswer.Single("Blue")), model.answers(item))
    }

    @Test fun submitWaitsForOneAnswer() {
        val item = ask(color, note)
        val model = actions(item)
        val state = MutableStateFlow(InboxActionState())
        fun submit(check: Beta25TestScreen.() -> Unit) = shown({
            WithNavigator { InboxRequestBody(item, false, model, state.value, onApprove = {}, onOpenThread = null) }
        }, check)
        submit { assertFalse("${texts()}", isEnabled("Submit answers")) }
        model.select(item, color, "Red")
        submit { assertTrue("${texts()}", isEnabled("Submit answers")) }
    }

    @Composable
    private fun WithNavigator(content: @Composable () -> Unit) =
        CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()), content = content)

    // MARK: Memory folder

    @Test fun theFolderOfTheMemoryIsTheOneTheComputerNames() {
        assertEquals("~/.goat2-dev/memory", memoryRootLabel("/Users/jun/.goat2-dev/memory"))
        assertEquals("~/.goat2/memory", memoryRootLabel(" /home/ubuntu/.goat2/memory "))
        assertEquals("""~\goat\memory""", memoryRootLabel("""C:\Users\jun\goat\memory"""))
        assertEquals("/srv/memory", memoryRootLabel("/srv/memory"))
        assertEquals("/Users2/x", memoryRootLabel("/Users2/x"))
    }

    @Test fun theBrowserReportsTheFolderAndNamesItWhileTheComputerIsAway() {
        val named = mutableListOf<String>()
        val client = object : GoatMemoryClient by PreviewLibraryStore() {
            override suspend fun memoryStatus(environmentId: String) = MemoryStatus(1, 0, false, rootPath = "/Users/jun/.goat2-dev/memory")
        }
        shown({ MemoryBrowser(client, "env", "mini", true, true, false, "", {}, null, onRootPath = { named += it }) }) {
            assertTrue("${texts()}", settleUntil { named.isNotEmpty() })
        }
        assertEquals(listOf("/Users/jun/.goat2-dev/memory"), named)
        val empty = object : GoatMemoryClient by client {
            override suspend fun memoryListFiles(environmentId: String) = emptyList<MemoryFile>()
        }
        shown({ MemoryBrowser(empty, "env", "mini", true, true, false, "", {}, null) }) {
            assertTrue("${texts()}", settleUntil { has("Memories saved on mini in ~/.goat2-dev/memory will appear here.") })
        }
        shown({ MemoryBrowser(client, "env", "mini", false, true, false, "", {}, null, rootPath = named.single()) }) {
            assertTrue("${texts()}", has("Memory files in ~/.goat2-dev/memory become available once this machine reconnects."))
        }
        shown({ MemoryBrowser(client, "env", "mini", false, true, false, "", {}, null) }) {
            assertTrue("no folder is made up: ${texts()}", has("Memory files become available once this machine reconnects."))
        }
    }

    // MARK: Primary computer

    @Test fun noComputerIsThisComputerOnAPhone() {
        val hub = BotPoolChoice("n1", "Mac mini", online = true, local = true)
        assertEquals("Mac mini", poolChoiceLabel(hub, BotText(korean = false)))
        assertEquals("Mac mini", poolChoiceLabel(hub, BotText(korean = true)))
        assertEquals("Laptop (asleep or offline)", poolChoiceLabel(BotPoolChoice("n2", "Laptop", online = false, local = false), BotText(korean = false)))
    }
}
