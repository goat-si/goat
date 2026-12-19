package si.goat.mobile.parity6

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.mutableIntStateOf
import android.os.Looper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.conversationfind.HistorySearchClient
import si.goat.mobile.features.conversationfind.HistorySearchRequest
import si.goat.mobile.features.conversationfind.HistorySearchResult
import si.goat.mobile.features.conversationfind.historySearchClientFor
import si.goat.mobile.features.devicepreview.isGoatEntryOnTop
import si.goat.mobile.features.voiceinput.GlobalVoiceInputRegistry
import si.goat.mobile.features.voiceinput.VoiceDraftBinding
import si.goat.mobile.features.voiceinput.VoiceDraftSnapshot
import si.goat.mobile.features.voiceinput.VoiceInputBar
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.ui.theme.GoatNativeTheme

/** Review round 1 of the parity pass 6 PR: focus under a sheet, history hits with nowhere to go, Stop and send across recomposition. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35]) // Own Robolectric sandbox: Compose binds its main dispatcher to the first Choreographer per sandbox (A1 devlog).
class Wave11FParity6ReviewR1Test {
    /** RN DevicePreviewRouteScreen.tsx:105,132: useIsFocused is false while another route covers the preview. */
    @Test fun deviceEntryIsFocusedOnlyOnTopOfTheStack() {
        val ref = GoatThreadRef("env", "thr")
        val preview = GoatStackEntry(1, GoatRoute.ThreadDevicePreview(ref))
        val cover = GoatStackEntry(2, GoatRoute.ThreadBrowserPreview(ref))
        assertTrue(isGoatEntryOnTop(listOf(preview), 1))
        assertFalse(isGoatEntryOnTop(listOf(preview, cover), 1))
        assertTrue(isGoatEntryOnTop(listOf(preview, cover), 2))
        assertTrue(isGoatEntryOnTop(emptyList(), null))
    }

    /** RN ConversationFind.tsx:85: a history hit always has somewhere to go, so Search history needs an open handler. */
    @Test fun searchHistoryNeedsAHandlerForHits() {
        val client = object : HistorySearchClient {
            override suspend fun search(request: HistorySearchRequest): HistorySearchResult = error("unused")
        }
        assertNull(historySearchClientFor("thr", client, canOpenHit = false))
        assertNotNull(historySearchClientFor("thr", client, canOpenHit = true))
        assertNull(historySearchClientFor("thr", null, canOpenHit = true))
    }

    /** RN useVoiceInputController.ts:42-50 clears a pending send on real focus loss only, never on a new callback. */
    @Test fun newSendCallbackDoesNotUnfocusTheComposer() {
        val registry = GlobalVoiceInputRegistry()
        val draft = object : VoiceDraftBinding {
            override fun capture() = VoiceDraftSnapshot("thread:t", "", 0, 0, 1)
            override fun commit(text: String, caret: Int) = Unit
        }
        val seen = mutableListOf<Set<String>>()
        val collector = CoroutineScope(Dispatchers.Unconfined)
        collector.launch { registry.snapshot.collect { seen += it.focusedOwners } }
        val tick = mutableIntStateOf(0)
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        activity.get().setContent {
            GoatNativeTheme(darkTheme = false) {
                val t = tick.intValue
                VoiceInputBar(ownerKey = "thread:t", draft = draft, onSend = { println(t) }, registry = registry)
            }
        }
        shadowOf(Looper.getMainLooper()).idle()
        assertTrue(registry.snapshot.value.focusedOwners.contains("thread:t"))
        val before = seen.size
        repeat(3) {
            tick.intValue += 1
            shadowOf(Looper.getMainLooper()).idle()
        }
        val after = seen.drop(before)
        assertTrue("composer lost focus on recomposition: $after", after.all { it.contains("thread:t") })
        collector.cancel()
        activity.pause().stop().destroy()
    }
}
