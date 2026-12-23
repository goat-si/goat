package si.goat.mobile.features.bots.face

import java.nio.ByteBuffer
import java.nio.ByteOrder

/** One square per layer that has a contour, at [shift] units to the right. */
internal fun faceFrame(shift: Float = 0f, lift: Float = 0f): BotFaceFrame {
    val square = floatArrayOf(4f, 4f, 20f, 4f, 20f, 20f, 4f, 20f)
    val eye = floatArrayOf(8f, 10f, 10f, 10f, 10f, 13f, 8f, 13f)
    val points = ByteBuffer.allocate((square.size + eye.size) * 4).order(ByteOrder.LITTLE_ENDIAN)
    (square + eye).forEach(points::putFloat)
    val ends = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putShort(4).putShort(8)
    return BotFaceFrame(
        1f, 0f, 0f, 1f, shift, 0f, lift,
        opacity = floatArrayOf(1f, 1f, 1f, 1f, 0f),
        firstContour = intArrayOf(0, 0, 1, 2, 2),
        contours = intArrayOf(0, 1, 1, 0, 0),
        points = points.array(), ends = ends.array(),
    )
}

/** An engine that writes down what it is told. It moves until [restMs] says how long it rests after the next step. */
internal class FakeBotFaceEngine(val rig: String, val seed: String, var sizeDp: Float, var face: BotFaceState) : BotFaceEngine {
    val calls = ArrayList<String>()
    val steps = ArrayList<Double>()
    var restMs = 0.0
    var isClosed = false

    private fun call(name: String) {
        check(!isClosed) { "$name after close" }
        calls += name
    }

    override fun setState(state: BotFaceState) { call("state $state"); face = state; restMs = 0.0 }
    override fun setSize(sizeDp: Float) { call("size $sizeDp"); this.sizeDp = sizeDp }
    override fun play(move: BotFaceMove) { call("play $move"); restMs = 0.0 }
    override fun lookAt(x: Float, y: Float, holdMs: Long) { call("look $x $y"); restMs = 0.0 }
    override fun tap() { call("tap"); restMs = 0.0 }
    override fun dragStart() { call("dragStart"); restMs = 0.0 }
    override fun dragBy(dxDp: Float, dyDp: Float, dtMs: Long) = call("dragBy $dxDp $dyDp")
    override fun dragEnd() = call("dragEnd")
    override fun advance(dtMs: Double) = call("advance ${dtMs.toLong()}")
    override fun step(dtMs: Double): BotFaceStep {
        check(!isClosed) { "step after close" }
        steps += dtMs
        return BotFaceStep(faceFrame(shift = steps.size * .01f), restMs)
    }
    override fun frame(): BotFaceFrame { call("frame"); return faceFrame() }
    override fun close() { check(!isClosed) { "closed twice" }; isClosed = true }
}

/** Opens [FakeBotFaceEngine]s and keeps them. */
internal class FakeBotFaceEngines {
    val opened = ArrayList<FakeBotFaceEngine>()
    val unclosed get() = opened.filterNot { it.isClosed }

    /** A stopped face leaves its engine without a size. */
    val moving get() = unclosed.filter { it.sizeDp > 0 }

    fun open(rig: String, seed: String, sizeDp: Float, state: BotFaceState): BotFaceEngine =
        FakeBotFaceEngine(rig, seed, sizeDp, state).also(opened::add)

    /** The size table of packages/bot-face/rig/face-rig.json. */
    fun rule(sizeDp: Float) = when {
        sizeDp >= 56 -> BotFaceSizeRule(60, touch = true)
        sizeDp >= 21 -> BotFaceSizeRule(30, touch = false)
        else -> BotFaceSizeRule(0, touch = false)
    }
}
