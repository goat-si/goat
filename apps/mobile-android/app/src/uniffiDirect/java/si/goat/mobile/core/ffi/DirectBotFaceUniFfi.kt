package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiBotFaceActivity
import expo.modules.goatpenrs.core.FfiBotFaceFrame
import expo.modules.goatpenrs.core.FfiBotFaceInput
import expo.modules.goatpenrs.core.FfiBotFaceMove
import expo.modules.goatpenrs.core.FfiBotFaceRequest
import expo.modules.goatpenrs.core.FfiBotFaceShell
import expo.modules.goatpenrs.core.FfiBotFaceState
import expo.modules.goatpenrs.core.FfiBotFaceTaskEnd
import expo.modules.goatpenrs.core.FfiBotFaceTaskOutcome
import expo.modules.goatpenrs.core.FfiBotFaceTasks
import expo.modules.goatpenrs.core.FfiBotFaceTrack
import expo.modules.goatpenrs.core.botFaceAdvanceState
import expo.modules.goatpenrs.core.botFaceReadingUntil
import expo.modules.goatpenrs.core.botFaceRest
import expo.modules.goatpenrs.core.botFaceSizeRule
import si.goat.mobile.features.bots.face.BotFaceEngine
import si.goat.mobile.features.bots.face.BotFaceFrame
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.face.BotFaceMove
import si.goat.mobile.features.bots.face.BotFaceSizeRule
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.face.BotFaceStep
import si.goat.mobile.features.bots.face.BotFaceTaskOutcome
import si.goat.mobile.features.bots.face.BotFaceTrack
import expo.modules.goatpenrs.core.BotFaceEngine as RustBotFaceEngine

/** The 3D bot face of the shared Rust library (`bot_face_ffi`). Every call is null when the library is not there. */
internal object DirectBotFaceUniFfi {
    fun openOrNull(rig: String, seed: String, sizeDp: Float, state: BotFaceState): BotFaceEngine? =
        linked { RustEngine(RustBotFaceEngine(rig, seed, sizeDp.toDouble(), state.toFfi())) }

    fun restOrNull(rig: String, state: BotFaceState): BotFaceFrame? = linked { botFaceRest(rig, state.toFfi()).toFrame() }

    fun sizeRuleOrNull(sizeDp: Float): BotFaceSizeRule? =
        linked { botFaceSizeRule(sizeDp.toDouble()).let { BotFaceSizeRule(it.fps.toInt(), it.touch) } }

    fun advanceStateOrNull(previous: BotFaceTrack?, input: BotFaceInput, isReading: Boolean, nowMs: Long): BotFaceTrack? = linked {
        val last = previous?.let { FfiBotFaceTrack(it.shown.toFfi(), it.lockedUntilMs, it.wakeAtMs) }
        val track = botFaceAdvanceState(last, input.toFfi(isReading), nowMs)
        BotFaceTrack(BotFaceState.valueOf(track.shown.name), track.lockedUntil, track.wakeAt)
    }

    fun readingUntilOrNull(messageAtMs: Long): Long? = linked { botFaceReadingUntil(messageAtMs) }

    /** A missing library or symbol is the one failure these calls have. */
    private inline fun <T> linked(call: () -> T): T? = try {
        call()
    } catch (_: LinkageError) {
        null
    }

    private class RustEngine(private val engine: RustBotFaceEngine) : BotFaceEngine {
        override fun setState(state: BotFaceState) = engine.setState(state.toFfi())
        override fun setSize(sizeDp: Float) = engine.setSize(sizeDp.toDouble())
        override fun play(move: BotFaceMove) = engine.play(FfiBotFaceMove.valueOf(move.name))
        override fun lookAt(x: Float, y: Float, holdMs: Long) = engine.lookAt(x.toDouble(), y.toDouble(), holdMs.toDouble())
        override fun tap() = engine.tap()
        override fun dragStart() = engine.dragStart()
        override fun dragBy(dxDp: Float, dyDp: Float, dtMs: Long) = engine.dragBy(dxDp.toDouble(), dyDp.toDouble(), dtMs.toDouble())
        override fun dragEnd() = engine.dragEnd()
        override fun advance(dtMs: Double) = engine.advance(dtMs)
        override fun step(dtMs: Double): BotFaceStep = engine.step(dtMs).let { BotFaceStep(it.frame?.toFrame(), it.nextWakeMs) }
        override fun frame(): BotFaceFrame = engine.frame().toFrame()
        override fun close() = engine.close()
    }

    private fun BotFaceState.toFfi() = FfiBotFaceState.valueOf(name)

    private fun FfiBotFaceFrame.toFrame() = BotFaceFrame(
        a.toFloat(), b.toFloat(), c.toFloat(), d.toFloat(), tx.toFloat(), ty.toFloat(), lift.toFloat(),
        opacity = FloatArray(layers.size) { layers[it].opacity.toFloat() },
        firstContour = IntArray(layers.size) { layers[it].firstContour.toInt() },
        contours = IntArray(layers.size) { layers[it].contours.toInt() },
        points = points,
        ends = ends,
    )

    private fun BotFaceInput.toFfi(isReading: Boolean) = FfiBotFaceInput(
        activity = if (isReading) FfiBotFaceActivity.READING else null,
        waitingCount = waitingCount.toUInt(),
        shell = shell?.let {
            FfiBotFaceShell(
                status = it.status,
                activityRunStatus = it.runStatus,
                latestRunStartHeld = false,
                pendingRequest = if (it.asksPerson) FfiBotFaceRequest(kind = "user_input", blocking = true) else null,
                latestRunCompletedAt = it.runCompletedAtMs,
                latestVisibleMessageAt = null,
                latestUserMessageAt = it.userMessageAtMs,
                createdAt = it.createdAtMs,
            )
        },
        tasks = tasks?.let { tasks ->
            val outcome = when (tasks.ended) {
                BotFaceTaskOutcome.COMPLETED -> FfiBotFaceTaskOutcome.COMPLETED
                BotFaceTaskOutcome.FAILED -> FfiBotFaceTaskOutcome.FAILED
                BotFaceTaskOutcome.CANCELLED -> FfiBotFaceTaskOutcome.CANCELLED
                null -> null
            }
            val at = tasks.endedAtMs
            FfiBotFaceTasks(
                waiting = tasks.waiting.toUInt(),
                active = tasks.active.toUInt(),
                ended = if (outcome != null && at != null) FfiBotFaceTaskEnd(outcome, at) else null,
            )
        },
        connecting = connecting,
    )
}
