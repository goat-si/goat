package expo.modules.goatnativecontrols

import android.app.Activity
import android.graphics.Rect
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorManager
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.lifecycle.Lifecycle
import androidx.window.layout.FoldingFeature
import expo.modules.core.ModuleRegistry
import expo.modules.core.interfaces.ActivityProvider
import expo.modules.core.interfaces.InternalModule
import expo.modules.kotlin.AppContext
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSensor

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
class GoatFoldPostureTest {
  private class TestActivityProvider(var activity: Activity?) : ActivityProvider, InternalModule {
    override fun getExportedInterfaces(): List<Class<*>> = listOf(ActivityProvider::class.java)
    override fun getCurrentActivity(): Activity? = activity
  }

  private class FakeFoldingFeature(
    override val bounds: Rect = Rect(900, 0, 900, 2000),
    override val orientation: FoldingFeature.Orientation = FoldingFeature.Orientation.VERTICAL,
    override val state: FoldingFeature.State = FoldingFeature.State.HALF_OPENED,
    override val isSeparating: Boolean = true,
    override val occlusionType: FoldingFeature.OcclusionType = FoldingFeature.OcclusionType.NONE,
  ) : FoldingFeature

  private fun createAppContext(activityProvider: TestActivityProvider): AppContext {
    val unsafeClass = Class.forName("sun.misc.Unsafe")
    val theUnsafe = unsafeClass.getDeclaredField("theUnsafe").apply { isAccessible = true }.get(null)
    val appContext = unsafeClass.getMethod("allocateInstance", Class::class.java)
      .invoke(theUnsafe, AppContext::class.java) as AppContext
    val registry = ModuleRegistry(listOf(activityProvider), emptyList())
    AppContext::class.java.getDeclaredField("legacyModuleRegistry").apply {
      isAccessible = true
    }.set(appContext, registry)
    return appContext
  }

  private fun setField(target: Any, name: String, value: Any?) {
    GoatFoldPostureView::class.java.getDeclaredField(name).apply {
      isAccessible = true
    }.set(target, value)
  }

  private fun getBooleanField(target: Any, name: String): Boolean =
    GoatFoldPostureView::class.java.getDeclaredField(name).apply {
      isAccessible = true
    }.getBoolean(target)

  private fun getField(target: Any, name: String): Any? =
    GoatFoldPostureView::class.java.getDeclaredField(name).apply {
      isAccessible = true
    }.get(target)

  private fun callMethod(target: Any, name: String, vararg args: Any?) {
    val method = GoatFoldPostureView::class.java.declaredMethods.single {
      it.name == name && it.parameterCount == args.size
    }
    method.isAccessible = true
    method.invoke(target, *args)
  }

  private fun fakeSensorEvent(sensor: Sensor, angle: Float): SensorEvent {
    val ctor = SensorEvent::class.java.getDeclaredConstructor(Int::class.javaPrimitiveType).apply {
      isAccessible = true
    }
    return ctor.newInstance(1).apply {
      this.sensor = sensor
      values[0] = angle
    }
  }

  @Test
  fun lifecycleStopUnregistersSensorAndBlocksLateWindowEmissionsUntilStart() {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity = controller.get()
    val sensorManager = activity.getSystemService(SensorManager::class.java)
    val hingeSensor = ShadowSensor.newInstance(Sensor.TYPE_HINGE_ANGLE)
    shadowOf(sensorManager).addSensor(hingeSensor)

    val activityProvider = TestActivityProvider(activity)
    val emittedEvents = mutableListOf<Map<String, Any>>()
    val view = GoatFoldPostureView(activity, createAppContext(activityProvider)).apply {
      onHingeEventForTest = { emittedEvents += it }
    }
    val container = FrameLayout(activity)
    activity.setContentView(container)
    container.addView(view, ViewGroup.LayoutParams(100, 100))

    assertNotNull(getField(view, "lifecycleOwner"))
    setField(view, "fold", FakeFoldingFeature(state = FoldingFeature.State.HALF_OPENED))
    callMethod(view, "listen", true)
    assertTrue(shadowOf(sensorManager).hasListener(view))

    // Activity moves to STOPPED: sensor must unregister and stopped guard must refuse listen(true).
    controller.pause().stop()
    assertEquals(Lifecycle.State.CREATED, activity.lifecycle.currentState)
    assertTrue(getBooleanField(view, "stopped"))
    assertFalse(shadowOf(sensorManager).hasListener(view))
    assertFalse(getBooleanField(view, "hasSensorReading"))

    // Simulate late WindowInfoTracker emission while stopped.
    callMethod(view, "listen", true)
    assertFalse(shadowOf(sensorManager).hasListener(view))

    // Activity returns to STARTED: sensor re-registers because fold != null.
    controller.start().resume()
    assertFalse(getBooleanField(view, "stopped"))
    assertTrue(shadowOf(sensorManager).hasListener(view))

    // Replacing activity detaches from previous LifecycleOwner and attaches to new one.
    val secondController = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val secondActivity = secondController.get()
    activityProvider.activity = secondActivity
    callMethod(view, "observeFold")
    assertTrue(getField(view, "lifecycleOwner") === secondActivity)

    // Stopping first activity no longer affects view after replacement.
    controller.pause().stop()
    assertFalse(getBooleanField(view, "stopped"))

    container.removeView(view)
    assertEquals(null, getField(view, "lifecycleOwner"))
    assertFalse(shadowOf(sensorManager).hasListener(view))
    secondController.pause().stop().destroy()
    controller.destroy()
  }

  @Test
  fun reportHonorsHalfOpenedBeforeFirstSensorEventAndClearsBentOnFlat() {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity = controller.get()
    val sensorManager = activity.getSystemService(SensorManager::class.java)
    val hingeSensor = ShadowSensor.newInstance(Sensor.TYPE_HINGE_ANGLE)
    shadowOf(sensorManager).addSensor(hingeSensor)

    val view = GoatFoldPostureView(activity, createAppContext(TestActivityProvider(activity))).apply {
      onHingeEventForTest = {}
    }
    val container = FrameLayout(activity)
    activity.setContentView(container)
    container.addView(view, ViewGroup.LayoutParams(100, 100))

    // Before any sensor event arrives, HALF_OPENED should still report a hinge.
    setField(view, "fold", FakeFoldingFeature(state = FoldingFeature.State.HALF_OPENED))
    callMethod(view, "report")
    val initialReported = getField(view, "reported") as Map<*, *>
    assertTrue("Expected non-empty hinge before first sensor event", initialReported.isNotEmpty())

    // Sensor event reports bent (< 170 deg) -> hasSensorReading becomes true, bent becomes true.
    view.onSensorChanged(fakeSensorEvent(hingeSensor, 120f))
    assertTrue(getBooleanField(view, "hasSensorReading"))
    assertTrue(getBooleanField(view, "bent"))

    // Transitioning to FLAT clears bent = false and reports empty hinge.
    setField(view, "fold", FakeFoldingFeature(state = FoldingFeature.State.FLAT))
    callMethod(view, "report")
    assertFalse(getBooleanField(view, "bent"))
    val flatReported = getField(view, "reported") as Map<*, *>
    assertTrue("Expected empty hinge when FLAT", flatReported.isEmpty())

    container.removeView(view)
    controller.pause().stop().destroy()
  }
}
