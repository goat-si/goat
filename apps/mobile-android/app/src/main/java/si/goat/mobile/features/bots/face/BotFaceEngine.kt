package si.goat.mobile.features.bots.face

import si.goat.mobile.core.ffi.DirectBotFaceUniFfi

/** What a bot's face says (`FfiBotFaceState`). */
enum class BotFaceState { IDLE, READING, WORKING, CONNECTING, WAITING, FAILED, FINISHED, SLEEPING }

enum class BotFaceMove { INSPECT, SPIN, FLIP, HEADBUTT, HOP, NOD, SHAKE, FLICK, WAKE }

/** The layers of a picture, in the order they are drawn. */
internal enum class BotFaceLayer { BACK, BODY, EYES, FRONT, NEAR }

/**
 * One picture of a face in units of the "2 2 20 20" box (`FfiBotFaceFrame`). The arrays with one entry per layer follow
 * [BotFaceLayer]. [points] holds x, y pairs as little-endian floats and [ends] the point index after each contour as
 * little-endian shorts.
 */
internal class BotFaceFrame(
    val a: Float, val b: Float, val c: Float, val d: Float, val tx: Float, val ty: Float,
    /** Height above the ground, for the shadow. */
    val lift: Float,
    val opacity: FloatArray,
    val firstContour: IntArray,
    val contours: IntArray,
    val points: ByteArray,
    val ends: ByteArray,
)

/** [frame] is null when the picture is the one the engine gave last. [nextWakeMs] is 0 while the face moves. */
internal class BotFaceStep(val frame: BotFaceFrame?, val nextWakeMs: Double)

internal data class BotFaceSizeRule(val fps: Int, val touch: Boolean)

/** One moving face in the shared Rust engine. Sizes and distances are in dp. Closing it frees the native object. */
internal interface BotFaceEngine : AutoCloseable {
    fun setState(state: BotFaceState)
    fun setSize(sizeDp: Float)
    fun play(move: BotFaceMove)

    /** -1 to 1 from the face centre, y up. */
    fun lookAt(x: Float, y: Float, holdMs: Long)
    fun tap()
    fun dragStart()
    fun dragBy(dxDp: Float, dyDp: Float, dtMs: Long)
    fun dragEnd()
    fun advance(dtMs: Double)
    fun step(dtMs: Double): BotFaceStep

    /** The picture for now. A view that is new, or that showed a still picture, starts with it. */
    fun frame(): BotFaceFrame
}

/** The shared face library. A build without it (the hosted unit tests) has no engine and keeps the plain still drawing. */
internal object BotFaceLibrary {
    private val rests = HashMap<Pair<String, BotFaceState>, BotFacePicture>()

    val isLinked: Boolean by lazy { DirectBotFaceUniFfi.restOrNull(GOAT_RIG, BotFaceState.IDLE) != null }

    fun open(rig: String, seed: String, sizeDp: Float, state: BotFaceState): BotFaceEngine? =
        DirectBotFaceUniFfi.openOrNull(rig, seed, sizeDp, state)

    /** The still picture of a state. It is the same for every bot and size, so each one is read once. UI thread only. */
    fun rest(rig: String, state: BotFaceState): BotFacePicture? = rests[rig to state]
        ?: DirectBotFaceUniFfi.restOrNull(rig, state)?.let { frame ->
            BotFacePicture().also { it.load(frame); rests[rig to state] = it }
        }

    fun sizeRule(sizeDp: Float): BotFaceSizeRule = DirectBotFaceUniFfi.sizeRuleOrNull(sizeDp) ?: STILL

    const val GOAT_RIG = "goat"
    private val STILL = BotFaceSizeRule(fps = 0, touch = false)
}
