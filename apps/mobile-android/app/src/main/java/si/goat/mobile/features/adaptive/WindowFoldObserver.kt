package si.goat.mobile.features.adaptive

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map

/**
 * Where the adaptive workspace learns about the window's fold. The app uses [JetpackWindowFoldSource]; tests
 * and headless renders provide a fixed fold through [LocalWindowFoldSource], so the layout logic never needs a
 * device. RN reads the same Jetpack WindowManager feature (GoatFoldPostureModule.kt, native/AndroidHingeObserver.android.tsx).
 */
fun interface WindowFoldSource {
    /** The folds of [activity]'s window, in window dp, as they change. */
    fun folds(activity: Activity): Flow<WindowFold?>
}

/** Jetpack WindowManager: the primary FoldingFeature of the window, converted to live window dp. */
object JetpackWindowFoldSource : WindowFoldSource {
    override fun folds(activity: Activity): Flow<WindowFold?> {
        val trackerFlow = runCatching {
            WindowInfoTracker.getOrCreate(activity).windowLayoutInfo(activity)
        }.getOrNull() ?: return flowOf(null)
        return trackerFlow
            .map { info ->
                // Read displayMetrics.density per emission so cover/inner display density switches
                // on foldables never produce stale dp coordinates (`U-P0-8` / `U-P2-3`).
                val density = activity.resources.displayMetrics.density
                selectPrimaryFoldingFeature(info.displayFeatures.filterIsInstance<FoldingFeature>())
                    ?.toWindowFold(density)
            }
            .distinctUntilChanged()
    }
}

/**
 * Selects the highest-priority [FoldingFeature] when a window reports multiple display features:
 * occluding hinges first, then separating/half-opened folds, then any remaining fold feature.
 */
internal fun selectPrimaryFoldingFeature(features: List<FoldingFeature>): FoldingFeature? =
    features.firstOrNull { it.occlusionType == FoldingFeature.OcclusionType.FULL }
        ?: features.firstOrNull { it.isSeparating || it.state == FoldingFeature.State.HALF_OPENED }
        ?: features.firstOrNull()

/** A FoldingFeature in window dp (lib/adaptive-viewport.ts WindowFoldFeature). */
internal fun FoldingFeature.toWindowFold(density: Float): WindowFold {
    val safeDensity = if (density.isFinite() && density > 0f) density else 1f
    val rect = bounds
    return WindowFold(
        bounds = FoldRect(
            rect.left / safeDensity,
            rect.top / safeDensity,
            rect.width() / safeDensity,
            rect.height() / safeDensity,
        ),
        axis = if (orientation == FoldingFeature.Orientation.VERTICAL) FoldAxis.VERTICAL else FoldAxis.HORIZONTAL,
        halfOpened = state == FoldingFeature.State.HALF_OPENED,
        isSeparating = isSeparating,
        occluding = occlusionType == FoldingFeature.OcclusionType.FULL,
    )
}

/** The fold source of the running workspace. */
val LocalWindowFoldSource = staticCompositionLocalOf<WindowFoldSource> { JetpackWindowFoldSource }

/** The resolved [FoldPosture] provided by [AdaptiveWorkspaceLayout] for posture-aware descendants. */
val LocalWindowFoldPosture = staticCompositionLocalOf<FoldPosture> { FoldPosture.FLAT }

/**
 * The current fold of the activity window. Collected only while the activity is at least STARTED, and the
 * collection ends with the composition, so a recreated activity never keeps the old one's tracker alive.
 */
@Composable
fun rememberWindowFold(): State<WindowFold?> {
    val context = LocalContext.current
    val source = LocalWindowFoldSource.current
    val flow = remember(context, source) {
        val activity = context.findActivity()
        if (activity == null) flowOf(null) else source.folds(activity)
    }
    return flow.collectAsStateWithLifecycle(initialValue = null)
}

/** Observes the live [FoldPosture] derived from [rememberWindowFold] (`FLAT`, `BOOK`, `TABLETOP`, `DUAL_SCREEN`). */
@Composable
fun rememberWindowFoldPosture(): State<FoldPosture> {
    val context = LocalContext.current
    val source = LocalWindowFoldSource.current
    val flow = remember(context, source) {
        val activity = context.findActivity()
        if (activity == null) flowOf(FoldPosture.FLAT) else source.folds(activity).map(::foldPosture).distinctUntilChanged()
    }
    return flow.collectAsStateWithLifecycle(initialValue = FoldPosture.FLAT)
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}
