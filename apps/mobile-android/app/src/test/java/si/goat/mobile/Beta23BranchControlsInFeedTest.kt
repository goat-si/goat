package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.navigation.GoatThreadRef

/** The branch controls of lane A7 inside the user message row of lane A6. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta23branchfeed"])
class Beta23BranchControlsInFeedTest : Beta23BranchingHarness() {
    @Test
    fun aMessageInTheThreadIsEditedSwitchedAndCopiedFromItsFooter() {
        val client = BranchClient(load(branchedLines()))
        shown({
            ThreadDetailScreen(
                threadId = rawThread, coreClient = client, onNavigateBack = null, draftStore = drafts, onOpenThread = { opened += it },
                threadRef = GoatThreadRef(env, rawThread),
            )
        }) {
            assertFalse(has("Edit message") || has("Branch 2 of 2"))
            hostStatus(env, branching)
            val shown = texts()
            assertTrue("Edit, Fork, Copy in this order: $shown", Regex("Edit message.*Fork.*Copy message").containsMatchIn(shown.joinToString(" ")))
            assertTrue(has("Branch 2 of 2"))
            press("Previous branch")
            assertEquals(listOf("r2"), client.switches)
            press("Edit message")
            assertTrue("Edit opens the sheet with the message", typed() in listOf("Build it", "Use Kotlin"))
        }
    }
}
