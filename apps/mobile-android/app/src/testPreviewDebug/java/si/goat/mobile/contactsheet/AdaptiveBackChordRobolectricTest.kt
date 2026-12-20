package si.goat.mobile.contactsheet

import android.content.ClipboardManager
import android.view.KeyEvent
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import java.net.URLDecoder
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.ErrorCollector
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.designsystem.components.GoatHapticCue

/**
 * Pass-4 N5-109: Ctrl+[ goes through the same Back as the system (the open rail menu first, then the thread with its
 * stacked copies), and Ctrl+Shift+C copies the open thread's pull request link, or without one the thread as a
 * composer-context chip whose HTML carries RN's context fragment, with feedback (RN
 * HardwareKeyboardCommandProvider.tsx:98-110, 159, 175-199, 205-215; client-runtime threadReference.ts;
 * GoatComposerClipboard.kt; shared composerContextClipboard.ts decodeComposerContextClipboardHtml).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AdaptiveBackChordRobolectricTest {
    private val support = AdaptiveTestSupport()

    /** The two copy cases report separately, so one failing does not hide the other. */
    @get:Rule
    val errors = ErrorCollector()

    @After
    fun closeWindows() = support.closeWindows()

    @Test
    fun ctrlBracketGoesThroughBackAndCtrlShiftCCopiesTheThread() {
        val h = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(1280.dp, 800.dp))
        val activity = support.launch(h)
        h.openThread()
        support.ui.settle()
        support.ui.click("Navigation")
        support.ui.assertShows("Close")
        support.chord(activity, KeyEvent.KEYCODE_LEFT_BRACKET)
        assertFalse(support.ui.describeClickables().contains("Close"))
        assertEquals(1, h.navigator.stack.size)

        // A copy of the same thread stacked on it leaves with it.
        h.navigator.push(checkNotNull(h.navigator.topRoute))
        support.ui.settle()
        assertEquals(2, h.navigator.stack.size)
        support.chord(activity, KeyEvent.KEYCODE_LEFT_BRACKET)
        assertTrue(h.navigator.stack.isEmpty())

        val clipboard = activity.getSystemService(ClipboardManager::class.java)
        errors.checkSucceeds {
            // A thread without a pull request: the chip as text, and the HTML RN's paste reads the thread record from.
            h.haptics.reset()
            h.openThread(2)
            support.ui.settle()
            support.chord(activity, KeyEvent.KEYCODE_C, shift = true)
            val chipItem = checkNotNull(clipboard.primaryClip).getItemAt(0)
            assertEquals("[Team release notes draft](goat-context://v1/thread/thread_thread-fleet-sync)", chipItem.text.toString())
            val fragment = decodeContextFragment(checkNotNull(chipItem.htmlText) { "the chip clip has no HTML" })
            assertEquals(1, fragment.getInt("version"))
            assertEquals("host-cloud-pen", fragment.getJSONObject("source").getString("environmentId"))
            assertEquals(1, fragment.getJSONArray("records").length())
            val record = fragment.getJSONArray("records").getJSONObject(0)
            assertEquals("thread", record.getString("kind"))
            assertEquals("thread_thread-fleet-sync", record.getString("contextId"))
            assertEquals("Team release notes draft", record.getString("title"))
            assertEquals("host-cloud-pen", record.getString("environmentId"))
            assertEquals("thread-fleet-sync", record.getString("threadId"))
            // RN's paste keeps only records whose link is in the pasted text (referencedComposerContext).
            assertTrue(chipItem.text.toString().contains("/" + record.getString("contextId") + ")"))
            support.ui.assertShows("Thread copied")
            // RN copyThreadReference.ts:19-24: a light impact after the copy.
            assertEquals(listOf(GoatHapticCue.LIGHT_TAP), h.haptics.dispatchedCues)
        }
        errors.checkSucceeds {
            // A thread with a pull request: its link first, as plain text.
            h.haptics.reset()
            h.openThread(0)
            support.ui.settle()
            support.chord(activity, KeyEvent.KEYCODE_C, shift = true)
            val linkItem = checkNotNull(clipboard.primaryClip).getItemAt(0)
            assertEquals("https://github.com/goat-si/goat/pull/6423", linkItem.text.toString())
            assertNull(linkItem.htmlText)
            support.ui.assertShows("PR link copied")
            assertEquals(listOf(GoatHapticCue.LIGHT_TAP), h.haptics.dispatchedCues)
        }
    }

    /** RN decodeComposerContextClipboardHtml: the attribute's value, URI-decoded, parsed as JSON. */
    private fun decodeContextFragment(html: String): JSONObject {
        val match = checkNotNull(Regex("data-goat-context-fragment=\"([^\"]+)\"").find(html)) { "no fragment in " + html }
        return JSONObject(URLDecoder.decode(match.groupValues[1], "UTF-8"))
    }
}
