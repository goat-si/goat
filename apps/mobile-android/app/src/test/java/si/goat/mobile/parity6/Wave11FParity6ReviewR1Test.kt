package si.goat.mobile.parity6

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.mutableIntStateOf
import android.os.Looper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.voice.GlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceInputBar
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/** A new send callback does not take the focus from the composer, so "Stop and send" is not lost. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35]) // Own Robolectric sandbox: Compose binds its main dispatcher to the first Choreographer per sandbox (A1 devlog).
class Wave11FParity6ReviewR1Test {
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
