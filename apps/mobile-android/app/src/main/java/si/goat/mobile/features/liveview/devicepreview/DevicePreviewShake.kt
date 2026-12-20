package si.goat.mobile.features.liveview.devicepreview

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.SystemClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlin.math.hypot

/** RN `shakeDetector.ts:10-12` defaults and `DevicePreviewRouteScreen.tsx:138` 50ms interval. */
const val DEFAULT_SHAKE_THRESHOLD_G: Double = 1.8
const val DEFAULT_SHAKE_WINDOW_MS: Long = 600L
const val DEFAULT_SHAKE_COOLDOWN_MS: Long = 1_000L
const val SHAKE_SAMPLING_PERIOD_US: Int = 50_000
const val STANDARD_GRAVITY_MPS2: Double = SensorManager.STANDARD_GRAVITY.toDouble()

/**
 * Accelerometer reading in g (gravity included), matching RN `shakeDetector.ts:1-7`.
 */
data class AccelerationSample(
    val xG: Double,
    val yG: Double,
    val zG: Double,
    val timestampMs: Long,
) {
    companion object {
        fun fromMetersPerSecondSquared(
            x: Float,
            y: Float,
            z: Float,
            timestampMs: Long,
        ): AccelerationSample = AccelerationSample(
            xG = x.toDouble() / STANDARD_GRAVITY_MPS2,
            yG = y.toDouble() / STANDARD_GRAVITY_MPS2,
            zG = z.toDouble() / STANDARD_GRAVITY_MPS2,
            timestampMs = timestampMs,
        )
    }
}

data class ShakeDetectorState(
    val joltsMs: List<Long> = emptyList(),
    val lastShakeMs: Long? = null,
)

data class ShakeDetectionResult(
    val triggered: Boolean,
    val nextState: ShakeDetectorState,
)

/**
 * Pure shake detector ported from RN `apps/mobile/src/features/devices/shakeDetector.ts:9-25`.
 * Triggers when two jolts of magnitude >= [thresholdG] arrive within [windowMs], then enforces
 * [cooldownMs] debounce before another shake can trigger.
 */
fun evaluateShakeSample(
    state: ShakeDetectorState,
    sample: AccelerationSample,
    thresholdG: Double = DEFAULT_SHAKE_THRESHOLD_G,
    windowMs: Long = DEFAULT_SHAKE_WINDOW_MS,
    cooldownMs: Long = DEFAULT_SHAKE_COOLDOWN_MS,
): ShakeDetectionResult {
    if (!sample.xG.isFinite() || !sample.yG.isFinite() || !sample.zG.isFinite()) {
        return ShakeDetectionResult(triggered = false, nextState = state)
    }
    val lastShake = state.lastShakeMs
    if (lastShake != null && sample.timestampMs - lastShake < cooldownMs) {
        return ShakeDetectionResult(triggered = false, nextState = state)
    }
    val magnitude = hypot(hypot(sample.xG, sample.yG), sample.zG)
    if (magnitude < thresholdG) {
        return ShakeDetectionResult(triggered = false, nextState = state)
    }
    val recentJolts = state.joltsMs.filter { time ->
        val delta = sample.timestampMs - time
        delta in 0L..windowMs
    } + sample.timestampMs
    if (recentJolts.size < 2) {
        return ShakeDetectionResult(
            triggered = false,
            nextState = state.copy(joltsMs = recentJolts),
        )
    }
    return ShakeDetectionResult(
        triggered = true,
        nextState = ShakeDetectorState(joltsMs = emptyList(), lastShakeMs = sample.timestampMs),
    )
}

/**
 * Registers an Android [SensorManager] accelerometer listener only while [enabled] is true and the
 * screen's [Lifecycle] is at least [Lifecycle.State.RESUMED] (focused, foreground, and fullscreen),
 * matching RN `DevicePreviewRouteScreen.tsx:135-145`.
 */
@Composable
internal fun DevicePreviewShakeEffect(
    enabled: Boolean,
    onShake: () -> Unit,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val hapticFeedback = LocalHapticFeedback.current
    val currentOnShake by rememberUpdatedState(onShake)
    val sensorManager = remember(context) {
        context.getSystemService(Context.SENSOR_SERVICE) as? SensorManager
    }
    val accelerometer = remember(sensorManager) {
        sensorManager?.getDefaultSensor(Sensor.TYPE_ACCELEROMETER)
    }

    DisposableEffect(enabled, lifecycleOwner, sensorManager, accelerometer) {
        if (!enabled || sensorManager == null || accelerometer == null) {
            return@DisposableEffect onDispose {}
        }
        var detectorState = ShakeDetectorState()
        var registered = false
        val listener = object : SensorEventListener {
            override fun onSensorChanged(event: SensorEvent) {
                if (event.values.size < 3) return
                val timestampMs = if (event.timestamp > 0L) {
                    event.timestamp / 1_000_000L
                } else {
                    SystemClock.elapsedRealtime()
                }
                val sample = AccelerationSample.fromMetersPerSecondSquared(
                    x = event.values[0],
                    y = event.values[1],
                    z = event.values[2],
                    timestampMs = timestampMs,
                )
                val result = evaluateShakeSample(detectorState, sample)
                detectorState = result.nextState
                if (result.triggered) {
                    hapticFeedback.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    currentOnShake()
                }
            }

            override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit
        }
        fun syncRegistration() {
            val shouldRegister = lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
            if (shouldRegister && !registered) {
                detectorState = ShakeDetectorState()
                sensorManager.registerListener(listener, accelerometer, SHAKE_SAMPLING_PERIOD_US)
                registered = true
            } else if (!shouldRegister && registered) {
                sensorManager.unregisterListener(listener)
                registered = false
            }
        }
        val observer = LifecycleEventObserver { _, _ -> syncRegistration() }
        lifecycleOwner.lifecycle.addObserver(observer)
        syncRegistration()
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            if (registered) {
                sensorManager.unregisterListener(listener)
                registered = false
            }
        }
    }
}
