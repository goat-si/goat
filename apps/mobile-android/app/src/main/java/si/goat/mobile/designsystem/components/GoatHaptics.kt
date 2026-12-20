package si.goat.mobile.designsystem.components

import android.content.Context
import android.database.ContentObserver
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner

/**
 * Semantic tactile haptic cues mirroring iOS `GoatHaptics` (Wave 8C/8D).
 *
 * Callers emit intent-level cues rather than raw platform constants so mute,
 * reduce-motion, and API-level fallbacks stay centralized and unit-testable.
 */
enum class GoatHapticCue {
    /** Subtle tick for range segments, tabs, picker stops, and chart bar inspection. */
    SELECTION,

    /** Light confirmation for secondary controls and toggles. */
    LIGHT_TAP,

    /** Grounded tactile impact for primary actions, retry, and sheet transitions. */
    MEDIUM_IMPACT,

    /** Positive confirmation after an async action completes. */
    SUCCESS,

    /** Caution cue for boundary hits or degraded/offline state. */
    WARNING,

    /** Error or rejected action cue. */
    ERROR,

    /** Long-press / drag-lift activation cue. */
    LONG_PRESS,
}

/**
 * Runtime dispatch policy for [GoatHapticEngine].
 *
 * - [isMuted] unconditionally silences every cue.
 * - [reduceMotionEnabled] suppresses all tactile cues by default; set
 *   [allowEssentialOnReduceMotion] to `true` to keep only [GoatHapticCue.WARNING]
 *   and [GoatHapticCue.ERROR] active when reduce-motion is enabled.
 */
@Immutable
data class GoatHapticPolicy(
    val isMuted: Boolean = false,
    val reduceMotionEnabled: Boolean = false,
    val allowEssentialOnReduceMotion: Boolean = false,
) {
    fun shouldDispatch(cue: GoatHapticCue): Boolean {
        if (isMuted) return false
        if (reduceMotionEnabled) {
            return allowEssentialOnReduceMotion &&
                (cue == GoatHapticCue.WARNING || cue == GoatHapticCue.ERROR)
        }
        return true
    }
}

/** Testable boundary for semantic tactile haptic feedback. */
interface GoatHapticEngine {
    val policy: GoatHapticPolicy

    /** Dispatches [cue] if allowed by [policy]; returns `true` when dispatched. */
    fun perform(cue: GoatHapticCue): Boolean

    fun selection(): Boolean = perform(GoatHapticCue.SELECTION)

    fun lightTap(): Boolean = perform(GoatHapticCue.LIGHT_TAP)

    fun mediumImpact(): Boolean = perform(GoatHapticCue.MEDIUM_IMPACT)

    fun success(): Boolean = perform(GoatHapticCue.SUCCESS)

    fun warning(): Boolean = perform(GoatHapticCue.WARNING)

    fun error(): Boolean = perform(GoatHapticCue.ERROR)

    fun longPress(): Boolean = perform(GoatHapticCue.LONG_PRESS)
}

/**
 * Pure platform mapping between [GoatHapticCue], Android [HapticFeedbackConstants],
 * and Compose [HapticFeedbackType], guarded for API 24..35.
 */
object GoatHapticMapping {
    fun toAndroidConstant(
        cue: GoatHapticCue,
        sdkInt: Int = Build.VERSION.SDK_INT,
    ): Int = when (cue) {
        GoatHapticCue.SELECTION -> if (sdkInt >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            HapticFeedbackConstants.SEGMENT_TICK
        } else {
            HapticFeedbackConstants.CLOCK_TICK
        }

        GoatHapticCue.LIGHT_TAP -> HapticFeedbackConstants.KEYBOARD_TAP

        GoatHapticCue.MEDIUM_IMPACT -> HapticFeedbackConstants.CONTEXT_CLICK

        GoatHapticCue.SUCCESS -> if (sdkInt >= Build.VERSION_CODES.R) {
            HapticFeedbackConstants.CONFIRM
        } else {
            HapticFeedbackConstants.CONTEXT_CLICK
        }

        GoatHapticCue.WARNING,
        GoatHapticCue.ERROR,
        -> if (sdkInt >= Build.VERSION_CODES.R) {
            HapticFeedbackConstants.REJECT
        } else {
            HapticFeedbackConstants.LONG_PRESS
        }

        GoatHapticCue.LONG_PRESS -> HapticFeedbackConstants.LONG_PRESS
    }

    fun toComposeHapticType(cue: GoatHapticCue): HapticFeedbackType = when (cue) {
        GoatHapticCue.SELECTION,
        GoatHapticCue.LIGHT_TAP,
        -> HapticFeedbackType.TextHandleMove

        GoatHapticCue.MEDIUM_IMPACT,
        GoatHapticCue.SUCCESS,
        GoatHapticCue.WARNING,
        GoatHapticCue.ERROR,
        GoatHapticCue.LONG_PRESS,
        -> HapticFeedbackType.LongPress
    }
}

/**
 * Android [View]-backed engine using native [HapticFeedbackConstants] while honoring
 * Android system haptic preferences (never passing `FLAG_IGNORE_GLOBAL_SETTING`).
 */
class ViewGoatHapticEngine(
    private val view: View,
    override val policy: GoatHapticPolicy = GoatHapticPolicy(),
    private val sdkInt: Int = Build.VERSION.SDK_INT,
) : GoatHapticEngine {
    override fun perform(cue: GoatHapticCue): Boolean {
        if (!policy.shouldDispatch(cue)) return false
        return view.performHapticFeedback(GoatHapticMapping.toAndroidConstant(cue, sdkInt))
    }
}

/**
 * Compose [HapticFeedback]-backed engine for previews, Compose-only hosts, and unit tests.
 */
class ComposeGoatHapticEngine(
    private val hapticFeedback: HapticFeedback,
    override val policy: GoatHapticPolicy = GoatHapticPolicy(),
) : GoatHapticEngine {
    override fun perform(cue: GoatHapticCue): Boolean {
        if (!policy.shouldDispatch(cue)) return false
        hapticFeedback.performHapticFeedback(GoatHapticMapping.toComposeHapticType(cue))
        return true
    }
}

/**
 * Deterministic in-memory recorder for unit testing haptic dispatch and suppression.
 */
class RecordingGoatHapticEngine(
    override var policy: GoatHapticPolicy = GoatHapticPolicy(),
) : GoatHapticEngine {
    private val _dispatchedCues = mutableListOf<GoatHapticCue>()
    private val _suppressedCues = mutableListOf<GoatHapticCue>()

    val dispatchedCues: List<GoatHapticCue>
        get() = _dispatchedCues.toList()

    val suppressedCues: List<GoatHapticCue>
        get() = _suppressedCues.toList()

    override fun perform(cue: GoatHapticCue): Boolean {
        return if (policy.shouldDispatch(cue)) {
            _dispatchedCues += cue
            true
        } else {
            _suppressedCues += cue
            false
        }
    }

    fun reset() {
        _dispatchedCues.clear()
        _suppressedCues.clear()
    }
}

/** Silent engine used as default [LocalGoatHaptics] fallback. */
object NoOpGoatHapticEngine : GoatHapticEngine {
    override val policy: GoatHapticPolicy = GoatHapticPolicy(isMuted = true)

    override fun perform(cue: GoatHapticCue): Boolean = false
}

val LocalGoatHaptics = staticCompositionLocalOf<GoatHapticEngine> { NoOpGoatHapticEngine }

/**
 * Detects Android system "Remove animations" / reduce-motion preference safely across API 24+.
 */
fun isSystemReduceMotionEnabled(context: Context): Boolean = runCatching {
    val scale = Settings.Global.getFloat(
        context.contentResolver,
        Settings.Global.ANIMATOR_DURATION_SCALE,
        1f,
    )
    scale == 0f
}.getOrDefault(false)

/**
 * Live Compose state tracking Android's `ANIMATOR_DURATION_SCALE` setting via both a
 * [ContentObserver] and `ON_RESUME` refresh so toggling system reduce-motion updates immediately.
 */
@Composable
fun rememberSystemReduceMotionEnabled(): Boolean {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var reduceMotion by remember(context) {
        mutableStateOf(isSystemReduceMotionEnabled(context))
    }

    DisposableEffect(context, lifecycleOwner) {
        val refresh = { reduceMotion = isSystemReduceMotionEnabled(context) }
        val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                refresh()
            }
        }
        val uri = Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE)
        val registered = if (uri != null) {
            runCatching {
                context.contentResolver.registerContentObserver(uri, false, observer)
                true
            }.getOrDefault(false)
        } else {
            false
        }
        val lifecycleObserver = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                refresh()
            }
        }
        lifecycleOwner.lifecycle.addObserver(lifecycleObserver)
        refresh()

        onDispose {
            lifecycleOwner.lifecycle.removeObserver(lifecycleObserver)
            if (registered) {
                runCatching { context.contentResolver.unregisterContentObserver(observer) }
            }
        }
    }

    return reduceMotion
}

/**
 * Remembers a [GoatHapticEngine] wired to the current Android [View] (with Compose fallback
 * when running outside an attached Android view) and honoring live mute + reduce-motion policy.
 */
@Composable
fun rememberGoatHaptics(
    isMuted: Boolean = false,
    reduceMotionOverride: Boolean? = null,
    allowEssentialOnReduceMotion: Boolean = false,
): GoatHapticEngine {
    val view = LocalView.current
    val composeHaptic = LocalHapticFeedback.current
    val systemReduceMotion = rememberSystemReduceMotionEnabled()
    val reduceMotion = reduceMotionOverride ?: systemReduceMotion
    val policy = remember(isMuted, reduceMotion, allowEssentialOnReduceMotion) {
        GoatHapticPolicy(
            isMuted = isMuted,
            reduceMotionEnabled = reduceMotion,
            allowEssentialOnReduceMotion = allowEssentialOnReduceMotion,
        )
    }
    return remember(view, composeHaptic, policy) {
        if (view.isAttachedToWindow) {
            ViewGoatHapticEngine(view = view, policy = policy)
        } else {
            ComposeGoatHapticEngine(hapticFeedback = composeHaptic, policy = policy)
        }
    }
}

@Composable
fun ProvideGoatHaptics(
    engine: GoatHapticEngine = rememberGoatHaptics(),
    content: @Composable () -> Unit,
) {
    CompositionLocalProvider(LocalGoatHaptics provides engine, content = content)
}
