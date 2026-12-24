package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadUserMessageFooter
import si.goat.mobile.features.threads.detail.ThreadUserMessageRow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** What the Beta .23 lanes only do together. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta23integration"])
class Beta23IntegrationWiringTest : Beta22ThreadSteerSyncHarness() {
    private fun bubble(text: String, verify: Beta22TestScreen.() -> Unit) {
        ShadowChoreographer.setPaused(false)
        val item = ThreadFeedItem("m1", ThreadMessageKind.USER, "", text, "9:41", createdAtEpochMs = 1)
        val shown = Beta22TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) {
                    ThreadUserMessageRow(item, ThreadUserMessageFooter(null, false), onCopy = {}, onOpenThreadLink = {})
                }
            }
        }
        try {
            shown.settle()
            shown.verify()
        } finally {
            shown.close()
        }
    }

    /** Lists hold blocks since lane A1, and lane A6 draws the lists with a mention or a skill by itself. */
    @Test
    fun aListWithASkillKeepsItsNestedItemsAndTasks() = bubble(
        "1. run ${'$'}cxc-loop\n   - build\n   - test ${'$'}goat\n2. deploy\n\n- [x] done\n- [ ] open ${'$'}goat",
    ) {
        for (part in listOf("1.", "run ${'$'}cxc-loop", "◦", "build", "test ${'$'}goat", "2.", "deploy", "done", "open ${'$'}goat")) {
            assertTrue("$part in ${texts()}", has(part))
        }
        assertTrue("A task has a box: ${texts()}", texts().none { "[x]" in it || "[ ]" in it })
    }

    /** Code somebody pasted into a list is shown as code. It is not run as a chart or a page. */
    @Test
    fun codePastedIntoAListStaysCode() = bubble("- look at this\n  ```mermaid\n  graph TD; A-->B\n  ```") {
        assertTrue("${texts()}", has("look at this") && has("mermaid") && has("graph TD; A-->B"))
    }

    private fun waiting(id: String) = JSONObject(
        """{"seq":9,"type":"input.accepted","inputId":"$id","mode":"followup","from":{"kind":"user"},"text":"Then run the tests"}""",
    )

    /** The log line that accepts a message also makes a feed item. While it waits for the running turn, only its queue row shows. */
    @Test
    fun aMessageThatWaitsForTheRunningTurnShowsOnce() {
        val first = ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "First", "now", runId = "r0", createdAtEpochMs = 1)
        val same = ThreadFeedItem("m2", ThreadMessageKind.USER, "You", "Then run the tests", "now", runId = "r0", createdAtEpochMs = 2)
        val accepted = ThreadFeedItem("inp_wait", ThreadMessageKind.USER, "You", "Then run the tests", "now", createdAtEpochMs = 3)
        fun rows() = ThreadFeedPresenter.rows(
            ThreadFeedSourceResolver.resolve(snapshot(streaming = true).copy(items = listOf(accepted, same, first), outbox = ServerQueueAndHoldStore.serverQueuedFor(key))),
            ThreadFeedDisclosure(),
        )
        fun sent() = rows().filterIsInstance<ThreadFeedRow.Message>().map { it.message.item.id }
        fun queued() = rows().filterIsInstance<ThreadFeedRow.PendingMessage>().map { it.item.id }

        ServerQueueAndHoldStore.applyLiveLine(key, waiting("inp_wait"))
        assertEquals("An earlier message with the same words stays", listOf("m1", "m2"), sent())
        assertEquals(listOf("inp_wait"), queued())

        ServerQueueAndHoldStore.applyLiveLine(key, JSONObject("""{"seq":10,"type":"run.started","runId":"r1","inputIds":["inp_wait"]}"""))
        assertEquals("Its turn began, so it is a message now", listOf("m1", "m2", "inp_wait"), sent())
        assertFalse("inp_wait" in queued())
    }
}
