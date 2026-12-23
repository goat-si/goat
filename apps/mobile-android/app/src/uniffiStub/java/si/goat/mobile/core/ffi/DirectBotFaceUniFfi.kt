package si.goat.mobile.core.ffi

import si.goat.mobile.features.bots.face.BotFaceEngine
import si.goat.mobile.features.bots.face.BotFaceFrame
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.face.BotFaceSizeRule
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.face.BotFaceTrack

/** Compile-time stub for builds without the generated bindings (`expo.modules.goatpenrs.core.*`). */
@Suppress("UNUSED_PARAMETER")
internal object DirectBotFaceUniFfi {
    fun openOrNull(rig: String, seed: String, sizeDp: Float, state: BotFaceState): BotFaceEngine? = null
    fun restOrNull(rig: String, state: BotFaceState): BotFaceFrame? = null
    fun sizeRuleOrNull(sizeDp: Float): BotFaceSizeRule? = null
    fun advanceStateOrNull(previous: BotFaceTrack?, input: BotFaceInput, isReading: Boolean, nowMs: Long): BotFaceTrack? = null
    fun readingUntilOrNull(messageAtMs: Long): Long? = null
}
