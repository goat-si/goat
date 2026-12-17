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

    // Unfolding flat (a single-screen crease, which Jetpack reports as not separating) clears bent
    // and reports an empty hinge.
    setField(view, "fold", FakeFoldingFeature(state = FoldingFeature.State.FLAT, isSeparating = false))
    callMethod(view, "report")
    assertFalse(getBooleanField(view, "bent"))
    val flatReported = getField(view, "reported") as Map<*, *>
    assertTrue("Expected empty hinge when FLAT", flatReported.isEmpty())

    container.removeView(view)
    controller.pause().stop().destroy()
  }

  @Test
  fun detachClearsReportedHingeAndReattachReportsTheNewWindow() {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity = controller.get()
    val sensorManager = activity.getSystemService(SensorManager::class.java)
    shadowOf(sensorManager).addSensor(ShadowSensor.newInstance(Sensor.TYPE_HINGE_ANGLE))

    val emittedEvents = mutableListOf<Map<String, Any>>()
    val view = GoatFoldPostureView(activity, createAppContext(TestActivityProvider(activity))).apply {
      onHingeEventForTest = { emittedEvents += it }
    }
    val container = FrameLayout(activity)
    activity.setContentView(container)
    container.addView(view, ViewGroup.LayoutParams(100, 100))

    view.applyDisplayFeatures(listOf(FakeFoldingFeature(state = FoldingFeature.State.HALF_OPENED)))
    assertTrue("Expected a book-posture hinge", emittedEvents.last().isNotEmpty())
    assertTrue(shadowOf(sensorManager).hasListener(view))

    // Detaching (activity recreation, a cover/inner display switch that rebuilds the window) must not
    // leave the layout splitting around the hinge the old window had.
    container.removeView(view)
    assertTrue("Expected the stale hinge to be cleared on detach", emittedEvents.last().isEmpty())
    assertEquals(null, getField(view, "fold"))
    assertEquals(null, getField(view, "reported"))
    assertFalse(getBooleanField(view, "bent"))
    assertFalse(getBooleanField(view, "hasSensorReading"))
    assertFalse(shadowOf(sensorManager).hasListener(view))

    // Reattached, the view reports the window it now sees, even when that equals an earlier report.
    container.addView(view, ViewGroup.LayoutParams(100, 100))
    val beforeReattachReport = emittedEvents.size
    view.applyDisplayFeatures(listOf(FakeFoldingFeature(state = FoldingFeature.State.HALF_OPENED)))
    assertTrue(emittedEvents.size > beforeReattachReport)
    assertTrue(emittedEvents.last().isNotEmpty())

    container.removeView(view)
    controller.pause().stop().destroy()
  }

  @Test
  fun horizontalFlexPostureClearsVerticalHingeAndStopsSensor() {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity = controller.get()
    val sensorManager = activity.getSystemService(SensorManager::class.java)
    val hingeSensor = ShadowSensor.newInstance(Sensor.TYPE_HINGE_ANGLE)
    shadowOf(sensorManager).addSensor(hingeSensor)

    val emittedEvents = mutableListOf<Map<String, Any>>()
    val view = GoatFoldPostureView(activity, createAppContext(TestActivityProvider(activity))).apply {
      onHingeEventForTest = { emittedEvents += it }
    }
    val container = FrameLayout(activity)
    activity.setContentView(container)
    container.addView(view, ViewGroup.LayoutParams(100, 100))

    view.applyDisplayFeatures(listOf(FakeFoldingFeature(state = FoldingFeature.State.HALF_OPENED)))
    view.onSensorChanged(fakeSensorEvent(hingeSensor, 110f))
    assertTrue(getBooleanField(view, "bent"))
    assertTrue(emittedEvents.last().isNotEmpty())

    // Rotated into tabletop / Flex Mode the crease runs across the screen: no vertical split. The
    // horizontal fold is reported only as a feature, so layouts can keep content off it.
    view.applyDisplayFeatures(
      listOf(
        FakeFoldingFeature(
          bounds = Rect(0, 1000, 1800, 1000),
          orientation = FoldingFeature.Orientation.HORIZONTAL,
          state = FoldingFeature.State.HALF_OPENED,
        ),
      ),
    )
    val tabletop = emittedEvents.last()
    assertFalse("Expected no vertical hinge in a horizontal posture", tabletop.containsKey("windowX"))
    assertFalse(tabletop.containsKey("x"))
    assertEquals("horizontal", (tabletop["feature"] as Map<*, *>)["axis"])
    assertEquals(FoldingFeature.Orientation.HORIZONTAL, (getField(view, "fold") as FoldingFeature).orientation)
    assertFalse(getBooleanField(view, "bent"))
    assertFalse(getBooleanField(view, "hasSensorReading"))
    assertFalse(shadowOf(sensorManager).hasListener(view))

    // Back in book posture, the hinge returns from the platform state until the sensor reports again.
    view.applyDisplayFeatures(listOf(FakeFoldingFeature(state = FoldingFeature.State.HALF_OPENED)))
    assertTrue(emittedEvents.last().isNotEmpty())
    assertTrue(shadowOf(sensorManager).hasListener(view))

    container.removeView(view)
    controller.pause().stop().destroy()
  }

  private fun attachedView(
    activity: ComponentActivity,
    emitted: MutableList<Map<String, Any>>,
  ): Pair<GoatFoldPostureView, FrameLayout> {
    val view = GoatFoldPostureView(activity, createAppContext(TestActivityProvider(activity))).apply {
      onHingeEventForTest = { emitted += it }
    }
    val container = FrameLayout(activity)
    activity.setContentView(container)
    container.addView(view, ViewGroup.LayoutParams(100, 100))
    return view to container
  }

  @Test
  fun fullOcclusionReportsHingeAndFeatureWhileFlatWithoutTheAngleSensor() {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity = controller.get()
    val sensorManager = activity.getSystemService(SensorManager::class.java)
    shadowOf(sensorManager).addSensor(ShadowSensor.newInstance(Sensor.TYPE_HINGE_ANGLE))
    val emitted = mutableListOf<Map<String, Any>>()
    val (view, container) = attachedView(activity, emitted)
    val density = activity.resources.displayMetrics.density
    val gap = FakeFoldingFeature(
      bounds = Rect(1350, 0, 1434, 1800),
      state = FoldingFeature.State.FLAT,
      isSeparating = true,
      occlusionType = FoldingFeature.OcclusionType.FULL,
    )

    view.applyDisplayFeatures(listOf(gap))

    val event = emitted.last()
    assertEquals(1350 / density, event["windowX"])
    assertEquals(84 / density, event["width"])
    val feature = event["feature"] as Map<*, *>
    assertEquals("vertical", feature["axis"])
    assertEquals("flat", feature["state"])
    assertEquals("full", feature["occlusionType"])
    assertEquals(true, feature["isSeparating"])
    assertEquals(
      mapOf("x" to 1350 / density, "y" to 0 / density, "width" to 84 / density, "height" to 1800 / density),
      feature["bounds"],
    )
    // A dual-screen gap hides content at any angle, so the angle sensor is not consulted.
    assertFalse(shadowOf(sensorManager).hasListener(view))
    // The window size travels with the fold as observed, so a late event stays recognisably stale.
    val observedWidth = feature["windowWidth"]
    assertTrue("Expected the observed window width", observedWidth is Float && observedWidth > 0f)
    setField(view, "reported", null)
    view.layout(0, 0, 200, 200)
    callMethod(view, "report")
    assertEquals(observedWidth, (emitted.last()["feature"] as Map<*, *>)["windowWidth"])
    // Returning to the foreground must not start the angle sensor for a FULL gap.
    controller.pause().stop()
    controller.start().resume()
    assertFalse(shadowOf(sensorManager).hasListener(view))

    // An identical update is not reported again.
    val count = emitted.size
    view.applyDisplayFeatures(listOf(gap))
    assertEquals(count, emitted.size)

    container.removeView(view)
    assertTrue(emitted.last().isEmpty())
    controller.pause().stop().destroy()
  }

  @Test
  fun horizontalFoldReportsOnlyTheFeatureAndFlatNonSeparatingFoldsReportNothing() {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity = controller.get()
    val sensorManager = activity.getSystemService(SensorManager::class.java)
    shadowOf(sensorManager).addSensor(ShadowSensor.newInstance(Sensor.TYPE_HINGE_ANGLE))
    val emitted = mutableListOf<Map<String, Any>>()
    val (view, container) = attachedView(activity, emitted)

    view.applyDisplayFeatures(
      listOf(
        FakeFoldingFeature(
          bounds = Rect(0, 900, 2000, 900),
          orientation = FoldingFeature.Orientation.HORIZONTAL,
          state = FoldingFeature.State.HALF_OPENED,
          isSeparating = true,
        ),
      ),
    )
    val tabletop = emitted.last()
    assertFalse("A horizontal fold is not a book hinge", tabletop.containsKey("windowX"))
    assertEquals("horizontal", (tabletop["feature"] as Map<*, *>)["axis"])
    assertEquals("half-opened", (tabletop["feature"] as Map<*, *>)["state"])
    assertFalse(shadowOf(sensorManager).hasListener(view))

    view.applyDisplayFeatures(
      listOf(
        FakeFoldingFeature(
          bounds = Rect(0, 900, 2000, 900),
          orientation = FoldingFeature.Orientation.HORIZONTAL,
          state = FoldingFeature.State.FLAT,
          isSeparating = false,
        ),
      ),
    )
    assertTrue("A flat, non-separating fold reports no posture", emitted.last().isEmpty())

    container.removeView(view)
    controller.pause().stop().destroy()
  }

  @Test
  fun flatSeparatingVerticalFoldIsReportedWithoutTheAngleSensor() {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity = controller.get()
    val sensorManager = activity.getSystemService(SensorManager::class.java)
    val hingeSensor = ShadowSensor.newInstance(Sensor.TYPE_HINGE_ANGLE)
    shadowOf(sensorManager).addSensor(hingeSensor)
    val emitted = mutableListOf<Map<String, Any>>()
    val (view, container) = attachedView(activity, emitted)
    val density = activity.resources.displayMetrics.density
    // Lying flat, not occluding, but the platform still splits the window in two at the fold.
    val flatSeparating = FakeFoldingFeature(
      bounds = Rect(1080, 0, 1080, 1800),
      state = FoldingFeature.State.FLAT,
      isSeparating = true,
      occlusionType = FoldingFeature.OcclusionType.NONE,
    )

    view.applyDisplayFeatures(listOf(flatSeparating))

    val event = emitted.last()
    assertEquals(1080 / density, event["windowX"])
    val feature = event["feature"] as Map<*, *>
    assertEquals("vertical", feature["axis"])
    assertEquals("flat", feature["state"])
    assertEquals(true, feature["isSeparating"])
    assertEquals("none", feature["occlusionType"])
    // No angle is needed to know the window is split, so the sensor stays off, also after a restart.
    assertFalse(shadowOf(sensorManager).hasListener(view))
    assertFalse(GoatFoldPostureView.usesHingeSensor(flatSeparating))
    controller.pause().stop()
    controller.start().resume()
    assertFalse(shadowOf(sensorManager).hasListener(view))
    // A stray flat reading cannot clear it either.
    view.onSensorChanged(fakeSensorEvent(hingeSensor, 180f))
    assertTrue(emitted.last().isNotEmpty())

    // The same crease reported as not separating is a plain flat screen: nothing to avoid.
    view.applyDisplayFeatures(listOf(FakeFoldingFeature(bounds = Rect(1080, 0, 1080, 1800), state = FoldingFeature.State.FLAT, isSeparating = false)))
    assertTrue(emitted.last().isEmpty())

    container.removeView(view)
    controller.pause().stop().destroy()
  }

  @Test
  fun selectFoldPrefersFullOcclusionThenSeparationThenHalfOpened() {
    val book = FakeFoldingFeature(isSeparating = false, state = FoldingFeature.State.HALF_OPENED)
    val separating = FakeFoldingFeature(isSeparating = true, state = FoldingFeature.State.FLAT)
    val full = FakeFoldingFeature(
      orientation = FoldingFeature.Orientation.HORIZONTAL,
      isSeparating = true,
      occlusionType = FoldingFeature.OcclusionType.FULL,
    )
    assertTrue(GoatFoldPostureView.selectFold(listOf(book, separating, full)) === full)
    assertTrue(GoatFoldPostureView.selectFold(listOf(book, separating)) === separating)
    assertTrue(GoatFoldPostureView.selectFold(listOf(book)) === book)
    assertEquals(null, GoatFoldPostureView.selectFold(emptyList()))
    assertFalse(GoatFoldPostureView.usesHingeSensor(full))
    assertTrue(GoatFoldPostureView.usesHingeSensor(book))
  }
}
