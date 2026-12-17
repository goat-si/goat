package expo.modules.goatnativecontrols

import android.app.Activity
import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Build
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.window.layout.DisplayFeature
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import androidx.window.layout.WindowMetricsCalculator
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

class GoatFoldPostureModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatFoldPosture")

    View(GoatFoldPostureView::class) {
      Events("onHingeChange")
    }
  }
}

/**
 * Reports the window's fold.
 *
 * Legacy fields (`x` in this view's dp, `windowX`, `width`) describe a vertical hinge while the device is
 * bent like a book, or while a vertical fold fully hides content (a dual-screen gap, even lying flat).
 * The `feature` field carries the whole fold in window dp for every posture that matters to layout:
 * FULL occlusion, a vertical book fold, and a horizontal (tabletop) fold that separates or is half
 * opened. A flat, non-separating fold reports nothing, so a wide flat foldable lays out by width.
 * The hinge sensor is only registered while a vertical, non-occluding fold is on screen and the
 * lifecycle is started.
 */
class GoatFoldPostureView(
  context: Context,
  appContext: AppContext
) : ExpoView(context, appContext), SensorEventListener {
  private val onHingeChange by EventDispatcher()
  private val sensorManager = context.getSystemService(SensorManager::class.java)
  private val hingeSensor =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      sensorManager?.getDefaultSensor(Sensor.TYPE_HINGE_ANGLE)
    } else {
      null
    }
  private var scope: CoroutineScope? = null
  private var observedActivity: Activity? = null
  private var lifecycleOwner: LifecycleOwner? = null
  private var fold: FoldingFeature? = null
  // The window size (px) when the fold was observed. Sent with the fold so JavaScript can drop a
  // fold measured for a window that has since rotated or resized; never re-read at report time.
  private var foldWindowSize: Pair<Int, Int>? = null
  private var listening = false
  private var stopped = false
  private var bent = false
  private var hasSensorReading = false
  private var reported: Map<String, Any>? = null
  internal var onHingeEventForTest: ((Map<String, Any>) -> Unit)? = null

  private val lifecycleObserver = object : DefaultLifecycleObserver {
    override fun onStart(owner: LifecycleOwner) {
      stopped = false
      listen(fold?.let { usesHingeSensor(it) } == true)
    }

    override fun onStop(owner: LifecycleOwner) {
      stopped = true
      listen(false)
    }

    override fun onDestroy(owner: LifecycleOwner) {
      if (lifecycleOwner === owner) {
        owner.lifecycle.removeObserver(this)
        lifecycleOwner = null
      }
    }
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    observeFold()
  }

  private fun attachLifecycleObserver(owner: LifecycleOwner?) {
    if (lifecycleOwner === owner) return
    lifecycleOwner?.lifecycle?.removeObserver(lifecycleObserver)
    lifecycleOwner = owner
    if (owner != null) {
      stopped = !owner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
      owner.lifecycle.addObserver(lifecycleObserver)
    } else {
      stopped = false
    }
  }

  // The activity can be missing when the view first attaches, so layout passes retry.
  private fun observeFold() {
    if (!isAttachedToWindow) return
    val activity = appContext.currentActivity ?: return
    attachLifecycleObserver(activity as? LifecycleOwner)
    if (scope != null && observedActivity === activity) return
    if (observedActivity != null && observedActivity !== activity) {
      // The previous activity's fold says nothing about the new window until it reports its own.
      applyDisplayFeatures(emptyList())
    }
    scope?.cancel()
    observedActivity = activity
    scope = MainScope().also { scope ->
      scope.launch {
        WindowInfoTracker.getOrCreate(activity).windowLayoutInfo(activity).collect { info ->
          applyDisplayFeatures(info.displayFeatures)
        }
      }
    }
  }

  internal fun applyDisplayFeatures(features: List<DisplayFeature>) {
    fold = selectFold(features.filterIsInstance<FoldingFeature>())
    foldWindowSize = if (fold != null) currentWindowSize() else null
    listen(fold?.let { usesHingeSensor(it) } == true)
    report()
  }

  override fun onDetachedFromWindow() {
    scope?.cancel()
    scope = null
    observedActivity = null
    attachLifecycleObserver(null)
    // A detached view no longer sees the window: clear the hinge it reported so the layout does not
    // keep splitting around it, and forget it so a reattach reports the new window from scratch.
    applyDisplayFeatures(emptyList())
    reported = null
    super.onDetachedFromWindow()
  }

  override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
    super.onLayout(changed, left, top, right, bottom)
    observeFold()
    if (changed) report()
  }

  override fun onSensorChanged(event: SensorEvent) {
    // Pixel foldables report the hinge in 5° steps and rest at 175° when nearly flat. Snapping at
    // 170° and releasing at 175° keeps a resting hinge from flapping the layout.
    val angle = event.values[0]
    hasSensorReading = true
    bent = if (bent) angle < 175f else angle <= 170f
    report()
  }

  override fun onAccuracyChanged(sensor: Sensor, accuracy: Int) = Unit

  private fun listen(enabled: Boolean) {
    val shouldListen = enabled && !stopped
    if (!shouldListen) {
      if (listening) {
        sensorManager?.unregisterListener(this)
        listening = false
      }
      bent = false
      hasSensorReading = false
      return
    }
    if (listening || hingeSensor == null || sensorManager == null) return
    listening = true
    sensorManager.registerListener(this, hingeSensor, SensorManager.SENSOR_DELAY_UI)
  }

  private fun report() {
    val feature = fold
    if (feature?.state == FoldingFeature.State.FLAT) {
      bent = false
    }
    val hinge = if (feature != null && isActive(feature)) payload(feature) else emptyMap()
    if (hinge == reported) return
    reported = hinge
    onHingeEventForTest?.invoke(hinge) ?: onHingeChange(hinge)
  }

  private fun isActive(feature: FoldingFeature): Boolean {
    if (feature.occlusionType == FoldingFeature.OcclusionType.FULL) return true
    if (feature.orientation == FoldingFeature.Orientation.HORIZONTAL) {
      return feature.isSeparating || feature.state == FoldingFeature.State.HALF_OPENED
    }
    // A flat fold the platform still calls separating (two displays, or a crease the window spans
    // as two areas) splits the window whatever the hinge angle says.
    if (feature.state == FoldingFeature.State.FLAT && feature.isSeparating) return true
    // Without a hinge sensor (or before its first event), the platform's half-opened posture is the closest signal.
    return if (hingeSensor != null && hasSensorReading) {
      bent
    } else {
      feature.state == FoldingFeature.State.HALF_OPENED
    }
  }

  private fun payload(feature: FoldingFeature): Map<String, Any> {
    // One px to dp conversion, with the density of the window this view is attached to.
    val density = resources.displayMetrics.density
    val bounds = feature.bounds
    val described = mutableMapOf<String, Any>(
      "bounds" to mapOf(
        "x" to bounds.left / density,
        "y" to bounds.top / density,
        "width" to bounds.width() / density,
        "height" to bounds.height() / density
      ),
      "axis" to if (feature.orientation == FoldingFeature.Orientation.VERTICAL) "vertical" else "horizontal",
      "state" to if (feature.state == FoldingFeature.State.HALF_OPENED) "half-opened" else "flat",
      "isSeparating" to feature.isSeparating,
      "occlusionType" to if (feature.occlusionType == FoldingFeature.OcclusionType.FULL) "full" else "none"
    )
    // The window size lets JavaScript drop a late event measured for the previous window (rotation).
    foldWindowSize?.let { (width, height) ->
      described["windowWidth"] = width / density
      described["windowHeight"] = height / density
    }
    val result = mutableMapOf<String, Any>("feature" to described)
    if (feature.orientation == FoldingFeature.Orientation.VERTICAL) {
      val origin = IntArray(2).also { getLocationInWindow(it) }
      result["x"] = (bounds.left - origin[0]) / density
      result["windowX"] = bounds.left / density
      result["width"] = bounds.width() / density
    }
    return result
  }

  private fun currentWindowSize(): Pair<Int, Int>? {
    val activity = observedActivity ?: appContext.currentActivity ?: context as? Activity ?: return null
    val bounds = runCatching { WindowMetricsCalculator.getOrCreate().computeCurrentWindowMetrics(activity).bounds }
      .getOrNull()
    if (bounds != null && bounds.width() > 0 && bounds.height() > 0) return bounds.width() to bounds.height()
    val decor = activity.window?.decorView ?: return null
    return if (decor.width > 0 && decor.height > 0) decor.width to decor.height else null
  }

  internal companion object {
    /** A fully occluding fold first, then a separating one, then a half-opened one, then any. */
    fun selectFold(folds: List<FoldingFeature>): FoldingFeature? =
      folds.firstOrNull { it.occlusionType == FoldingFeature.OcclusionType.FULL }
        ?: folds.firstOrNull { it.isSeparating }
        ?: folds.firstOrNull { it.state == FoldingFeature.State.HALF_OPENED }
        ?: folds.firstOrNull()

    /**
     * The angle sensor only refines a vertical crease; a FULL gap, a flat separating fold or a
     * horizontal fold needs no angle.
     */
    fun usesHingeSensor(feature: FoldingFeature): Boolean =
      feature.orientation == FoldingFeature.Orientation.VERTICAL &&
        feature.occlusionType != FoldingFeature.OcclusionType.FULL &&
        !(feature.state == FoldingFeature.State.FLAT && feature.isSeparating)
  }
}
