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
 * Reports a vertical hinge, in this view's dp coordinates, while the device is bent like a book.
 * The hinge sensor is only registered while a vertical fold is on screen and the lifecycle is started.
 * A horizontal fold (tabletop or Flex Mode) is not a book posture: it reports no hinge and stops the sensor.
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
  private var listening = false
  private var stopped = false
  private var bent = false
  private var hasSensorReading = false
  private var reported: Map<String, Any>? = null
  internal var onHingeEventForTest: ((Map<String, Any>) -> Unit)? = null

  private val lifecycleObserver = object : DefaultLifecycleObserver {
    override fun onStart(owner: LifecycleOwner) {
      stopped = false
      listen(fold != null)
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
    fold = features.filterIsInstance<FoldingFeature>().firstOrNull {
      it.orientation == FoldingFeature.Orientation.VERTICAL
    }
    listen(fold != null)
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
    // Without a hinge sensor (or before its first event), the platform's half-opened posture is the closest signal.
    val aligned = feature != null &&
      if (hingeSensor != null && hasSensorReading) {
        bent
      } else {
        feature.state == FoldingFeature.State.HALF_OPENED
      }
    val hinge = if (aligned) {
      val nonNullFeature = requireNotNull(feature)
      val origin = IntArray(2).also { getLocationInWindow(it) }
      val density = resources.displayMetrics.density
      mapOf(
        "x" to (nonNullFeature.bounds.left - origin[0]) / density,
        "windowX" to nonNullFeature.bounds.left / density,
        "width" to nonNullFeature.bounds.width() / density
      )
    } else {
      emptyMap()
    }
    if (hinge == reported) return
    reported = hinge
    onHingeEventForTest?.invoke(hinge) ?: onHingeChange(hinge)
  }
}
