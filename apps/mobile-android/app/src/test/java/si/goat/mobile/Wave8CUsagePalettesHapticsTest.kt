package si.goat.mobile

import android.os.Build
import android.view.HapticFeedbackConstants
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.designsystem.components.ComposeGoatHapticEngine
import si.goat.mobile.designsystem.components.GoatHapticCue
import si.goat.mobile.designsystem.components.GoatHapticMapping
import si.goat.mobile.designsystem.components.GoatHapticPolicy
import si.goat.mobile.designsystem.components.NoOpGoatHapticEngine
import si.goat.mobile.designsystem.components.RecordingGoatHapticEngine

class Wave8CUsagePalettesHapticsTest {
    @Test
    fun goatHapticsDispatchesAllSemanticCuesAndRespectsMuteAndReduceMotion() {
        val engine = RecordingGoatHapticEngine()
        assertTrue(engine.selection())
        assertTrue(engine.lightTap())
        assertTrue(engine.mediumImpact())
        assertTrue(engine.success())
        assertTrue(engine.warning())
        assertTrue(engine.error())
        assertTrue(engine.longPress())
        assertEquals(
            listOf(
                GoatHapticCue.SELECTION,
                GoatHapticCue.LIGHT_TAP,
                GoatHapticCue.MEDIUM_IMPACT,
                GoatHapticCue.SUCCESS,
                GoatHapticCue.WARNING,
                GoatHapticCue.ERROR,
                GoatHapticCue.LONG_PRESS,
            ),
            engine.dispatchedCues,
        )
        assertTrue(engine.suppressedCues.isEmpty())

        // Muted suppresses everything
        engine.reset()
        engine.policy = GoatHapticPolicy(isMuted = true)
        GoatHapticCue.entries.forEach { cue ->
            assertFalse("muted policy must suppress $cue", engine.perform(cue))
        }
        assertTrue(engine.dispatchedCues.isEmpty())
        assertEquals(GoatHapticCue.entries.toList(), engine.suppressedCues)

        // Reduce motion (default allowEssentialOnReduceMotion = false) suppresses all cues
        engine.reset()
        engine.policy = GoatHapticPolicy(reduceMotionEnabled = true)
        GoatHapticCue.entries.forEach { cue ->
            assertFalse("reduce-motion policy must suppress $cue", engine.perform(cue))
        }
        assertTrue(engine.dispatchedCues.isEmpty())

        // Reduce motion with essential cues allowed dispatches only WARNING & ERROR
        engine.reset()
        engine.policy = GoatHapticPolicy(
            reduceMotionEnabled = true,
            allowEssentialOnReduceMotion = true,
        )
        assertFalse(engine.selection())
        assertFalse(engine.lightTap())
        assertFalse(engine.mediumImpact())
        assertFalse(engine.success())
        assertTrue(engine.warning())
        assertTrue(engine.error())
        assertEquals(listOf(GoatHapticCue.WARNING, GoatHapticCue.ERROR), engine.dispatchedCues)

        // Muted always beats allowEssentialOnReduceMotion
        engine.reset()
        engine.policy = GoatHapticPolicy(
            isMuted = true,
            reduceMotionEnabled = true,
            allowEssentialOnReduceMotion = true,
        )
        assertFalse(engine.error())
        assertTrue(engine.dispatchedCues.isEmpty())
    }

    @Test
    fun composeAndAndroidHapticMappingsCoverApiLevelsCleanly() {
        val dispatched = mutableListOf<HapticFeedbackType>()
        val fakeComposeHaptic = object : HapticFeedback {
            override fun performHapticFeedback(hapticFeedbackType: HapticFeedbackType) {
                dispatched += hapticFeedbackType
            }
        }
        val composeEngine = ComposeGoatHapticEngine(fakeComposeHaptic)
        assertTrue(composeEngine.selection())
        assertTrue(composeEngine.mediumImpact())
        assertEquals(
            listOf(HapticFeedbackType.TextHandleMove, HapticFeedbackType.LongPress),
            dispatched,
        )

        val mutedComposeEngine = ComposeGoatHapticEngine(
            hapticFeedback = fakeComposeHaptic,
            policy = GoatHapticPolicy(isMuted = true),
        )
        assertFalse(mutedComposeEngine.selection())
        assertEquals(2, dispatched.size)

        assertFalse(NoOpGoatHapticEngine.selection())

        assertEquals(
            HapticFeedbackConstants.CLOCK_TICK,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.SELECTION, sdkInt = Build.VERSION_CODES.N),
        )
        assertEquals(
            HapticFeedbackConstants.CONFIRM,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.SUCCESS, sdkInt = Build.VERSION_CODES.R),
        )
        assertEquals(
            HapticFeedbackConstants.REJECT,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.ERROR, sdkInt = Build.VERSION_CODES.R),
        )
        assertEquals(
            HapticFeedbackConstants.SEGMENT_TICK,
            GoatHapticMapping.toAndroidConstant(
                GoatHapticCue.SELECTION,
                sdkInt = Build.VERSION_CODES.UPSIDE_DOWN_CAKE,
            ),
        )
    }

}
