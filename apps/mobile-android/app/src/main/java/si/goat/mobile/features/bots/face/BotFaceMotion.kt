package si.goat.mobile.features.bots.face

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import kotlin.math.ceil
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.ffi.DirectBotFaceUniFfi

/** What a face shows and whether it may move now. */
internal data class BotFaceWish(
    val state: BotFaceState,
    val sizeDp: Float,
    val place: BotFacePlace,
    /** Since when the bot works, which decides between two that work. */
    val sinceMs: Long?,
    /** On screen, in the open tab, in the foreground, with animations on. */
    val canMove: Boolean,
    /** When the newest failure happened, null when there is none or its time is not known. */
    val failedAtMs: Long? = null,
)

/**
 * The motion of one face. It asks [arbiter] for the screen's one motion, and has the engine only while it holds it.
 * [run] is the clock. It stops while the engine rests. UI thread only.
 */
@Stable
internal class BotFaceMotion(
    private val rig: String,
    private val seed: String,
    private val arbiter: BotFaceArbiter = BotFaceArbiter.screen,
    private val open: (rig: String, seed: String, sizeDp: Float, state: BotFaceState) -> BotFaceEngine? = BotFaceLibrary::open,
    private val sizeRule: (Float) -> BotFaceSizeRule = BotFaceLibrary::sizeRule,
    /** The time base of the frame clock. */
    private val nanoTime: () -> Long = System::nanoTime,
) : BotFaceArbiter.Face {
    internal var restFrameProvider: (rig: String, state: BotFaceState) -> BotFaceFrame? = DirectBotFaceUniFfi::restOrNull
    /** Which turn at moving this is, 0 while the face is still. */
    var turn by mutableIntStateOf(0)
        private set

    /** Counts the pictures loaded into [picture]. Read it only while drawing, so a frame redraws and never recomposes. */
    var pictures by mutableLongStateOf(0L)
        private set
    val picture = BotFacePicture()

    /** The failure this face has shaken its head for ([BotFaceWish.failedAtMs]). It does so once for each. */
    private var shakenFor: Long? = null

    /** The failure on screen had its shake. One without a time is taken for the same. */
    val hasShaken: Boolean get() = shakenFor != null && (wish?.failedAtMs ?: shakenFor) == shakenFor

    /** A failed face stays as its shake left it, with its head down. The still picture of the state holds the head up. */
    var showsLastPicture by mutableStateOf(false)
        private set

    fun answersTouch(sizeDp: Float): Boolean = sizeRule(sizeDp).touch

    private var wish: BotFaceWish? = null
    private var rule = BotFaceSizeRule(fps = 0, touch = false)
    private var engine: BotFaceEngine? = null
    private var turns = 0

    /** The state on screen before the last change. An engine that starts now moves from there. */
    private var shown: BotFaceState? = null

    private var lastFrame = NEVER
    private var isResting = false
    private var quietMs = 0.0
    var isIdleResting: Boolean = false
        private set
    private val inputs = Channel<Unit>(Channel.CONFLATED)
    private var isHeld = false
    private var lastTouch = NEVER

    /** Where the screen asked the face to look, for an engine that starts before that look is over. */
    private var look: Look? = null

    fun update(next: BotFaceWish) {
        val last = wish
        if (next == last) return
        quietMs = 0.0
        // While the face stays failed, a new time is news about the same failure. A new run would have shown in between.
        if (hasShaken && last?.state == BotFaceState.FAILED && next.state == BotFaceState.FAILED) shakenFor = next.failedAtMs ?: shakenFor
        // Without times, work is what separates two failures.
        val isAtWork = next.state == BotFaceState.WORKING || next.state == BotFaceState.READING
        if (isAtWork && shakenFor == UNKNOWN_TIME) shakenFor = null
        wish = next
        if (next.sizeDp != last?.sizeDp) {
            rule = sizeRule(next.sizeDp)
            input { setSize(next.sizeDp) }
        }
        if (next.state != last?.state) {
            showsLastPicture = false
            input { setState(next.state) }
        }
        if (isIdleResting) wakeUp()
        ask()
        shown = next.state
    }

    /** Wakes an idle face that went to rest after 60 seconds without touch or news. */
    fun wakeUp() {
        quietMs = 0.0
        if (!isIdleResting) return
        val activeEngine = engine ?: return
        val now = nanoTime()
        if (lastFrame != NEVER && now > lastFrame) {
            activeEngine.advance((now - lastFrame).toDouble() / NANOS_PER_MS)
            lastFrame = now
        }
        isIdleResting = false
        isResting = false
        inputs.trySend(Unit)
    }

    /** The face leaves the screen for good. */
    fun leave() {
        wish = null
        arbiter.leave(this)
    }

    fun play(move: BotFaceMove) = input { play(move) }

    fun lookAt(x: Float, y: Float, holdMs: Long) {
        look = if (holdMs > 0) Look(x, y, nanoTime() + holdMs * NANOS_PER_MS) else null
        input { lookAt(x, y, holdMs) }
    }

    fun tap() {
        if (!takeTouch()) return
        input { tap() }
    }

    fun dragStart() {
        if (!takeTouch()) return
        isHeld = true
        input { dragStart() }
    }

    fun dragBy(dxDp: Float, dyDp: Float, dtMs: Long) {
        if (!isHeld) return
        lastTouch = nanoTime()
        input { dragBy(dxDp, dyDp, dtMs) }
    }

    fun dragEnd() {
        if (!isHeld) return
        isHeld = false
        lastTouch = nanoTime()
        input { dragEnd() }
    }

    /** Runs while the face moves. It returns when the motion goes to another face. */
    suspend fun run() {
        while (engine != null) {
            val restMs = withFrameNanos(::onFrame)
            if (restMs > 0) rest(restMs)
        }
    }

    override fun onMotionGranted() {
        val wish = wish ?: return
        val from = shown ?: wish.state
        val opened = keptEngine(from, wish.sizeDp) ?: open(rig, seed, wish.sizeDp, from) ?: return
        if (from != wish.state) opened.setState(wish.state)
        // A failed state starts with its shake. This face has done that, so it starts from the end of it.
        if (wish.state == BotFaceState.FAILED && hasShaken) repeat(SETTLE_STEPS) { opened.advance(LONGEST_STEP_MS) }
        look?.let {
            val leftMs = (it.untilNanos - nanoTime()) / NANOS_PER_MS
            if (leftMs > 0) opened.lookAt(it.x, it.y, leftMs)
        }
        engine = opened
        lastFrame = NEVER
        quietMs = 0.0
        isIdleResting = false
        isResting = false
        show(opened.frame())
        turns += 1
        turn = turns
    }

    override fun onMotionTaken() {
        engine?.let {
            if (showsLastPicture && !isResting) endMoves(it)
            // Without a size it holds the still picture and forgets the moves it was in.
            it.setSize(0f)
            arbiter.keep(BotFaceArbiter.Kept(it, rig, seed, this, if (lastFrame == NEVER) nanoTime() else lastFrame))
        }
        engine = null
        isHeld = false
        isIdleResting = false
        quietMs = 0.0
        turn = 0
        inputs.trySend(Unit)
    }

    /** A failed face that stops in the middle of a move keeps the picture from the end of it. */
    private fun endMoves(engine: BotFaceEngine) {
        if (isHeld) engine.dragEnd()
        if (look != null) engine.lookAt(0f, 0f, 0)
        repeat(SETTLE_STEPS) { engine.advance(LONGEST_STEP_MS) }
        show(engine.frame())
    }

    /** The engine this bot moved with last. It hears of the time in between and starts from the still picture. */
    private fun keptEngine(from: BotFaceState, sizeDp: Float): BotFaceEngine? {
        val kept = arbiter.takeKept(rig, seed) ?: return null
        return kept.engine.apply {
            advance((nanoTime() - kept.stoppedNanos).coerceAtLeast(0).toDouble() / NANOS_PER_MS)
            setState(from)
            setSize(sizeDp)
        }
    }

    private fun ask() {
        val wish = wish ?: return
        val isOver = wish.state == BotFaceState.FAILED && hasShaken
        if (wish.canMove && wish.place != BotFacePlace.STILL && rule.fps > 0 && !isOver) {
            arbiter.claim(this, wish.state, wish.place, wish.sinceMs)
        } else {
            arbiter.release(this)
        }
    }

    /** Direct touch takes the motion. False when this face does not answer now. */
    private fun takeTouch(): Boolean {
        val wish = wish ?: return false
        if (!wish.canMove || wish.place == BotFacePlace.STILL || !rule.touch) return false
        quietMs = 0.0
        if (arbiter.owner !== this) arbiter.claim(this, wish.state, wish.place, wish.sinceMs)
        arbiter.touch(this)
        lastTouch = nanoTime()
        return engine != null
    }

    private fun endTouchWhenOver() {
        if (lastTouch == NEVER || touchLeftMs() > 0) return
        lastTouch = NEVER
        arbiter.endTouch(this)
        ask()
    }

    private fun touchLeftMs(): Long = when {
        lastTouch == NEVER || isHeld -> Long.MAX_VALUE
        else -> TOUCH_HOLD_MS - (nanoTime() - lastTouch) / NANOS_PER_MS
    }

    /** Moves the engine to this frame. Returns how long nothing changes, 0 while the face moves. */
    private fun onFrame(now: Long): Long {
        endTouchWhenOver()
        val engine = engine ?: return 0
        val passed = if (lastFrame == NEVER) 0L else (now - lastFrame).coerceAtLeast(0L)
        // A faster screen asks more often than the face is drawn.
        if (!isResting && lastFrame != NEVER && passed < NANOS_PER_SECOND / rule.fps - FRAME_SLACK_NANOS) return 0
        lastFrame = now
        val passedMs = passed.toDouble() / NANOS_PER_MS
        val step = engine.step(passedMs)
        step.frame?.let(::show)
        quietMs += passedMs
        isResting = step.nextWakeMs > 0
        val wish = wish
        if (wish?.state == BotFaceState.FAILED) {
            val isOver = step.nextWakeMs >= SETTLED_MS && !hasShaken
            if (isOver) shakenFor = wish.failedAtMs ?: UNKNOWN_TIME
            if (hasShaken) showsLastPicture = true
            if (isOver && lastTouch == NEVER) ask()
        }
        if (step.nextWakeMs > 0 && mayRest(wish, engine)) {
            isIdleResting = true
            return INDEFINITE_REST_MS
        }
        isIdleResting = false
        return ceil(step.nextWakeMs).toLong()
    }

    /** Between two moves an idle face mostly comes back to its still picture. It stops there, so no move is cut short. */
    private fun mayRest(wish: BotFaceWish?, activeEngine: BotFaceEngine): Boolean {
        if (wish?.state != BotFaceState.IDLE || quietMs < IDLE_LIMIT_MS || isHeld || lastTouch != NEVER) return false
        val rest = restFrameProvider(rig, wish.state) ?: return true
        return framesEqual(activeEngine.frame(), rest)
    }

    /** Waits without a frame until the engine moves again or an input comes. */
    private suspend fun rest(restMs: Long) {
        if (restMs == INDEFINITE_REST_MS) {
            val touchLeft = touchLeftMs().coerceAtLeast(0)
            if (touchLeft < Long.MAX_VALUE) {
                if (waitForInput(touchLeft)) return
                endTouchWhenOver()
                if (engine == null) return
            }
            inputs.receive()
            return
        }
        val touchLeft = touchLeftMs().coerceAtLeast(0)
        if (touchLeft < restMs) {
            if (waitForInput(touchLeft)) return
            endTouchWhenOver()
            if (engine == null || waitForInput(restMs - touchLeft)) return
        } else {
            waitForInput(restMs)
        }
    }

    private suspend fun waitForInput(ms: Long): Boolean = withTimeoutOrNull(ms) { inputs.receive() } != null

    private fun show(frame: BotFaceFrame) {
        picture.load(frame)
        pictures += 1
    }

    private inline fun input(call: BotFaceEngine.() -> Unit) {
        val engine = engine ?: return
        quietMs = 0.0
        isIdleResting = false
        if (isResting) {
            // The engine has not heard of this rest yet, and time after an input counts as motion.
            val now = nanoTime()
            if (now > lastFrame) {
                engine.advance((now - lastFrame).toDouble() / NANOS_PER_MS)
                lastFrame = now
            }
            isResting = false
        }
        engine.call()
        inputs.trySend(Unit)
    }

    private class Look(val x: Float, val y: Float, val untilNanos: Long)

    companion object {
        /** Keeps for which failure the face has shaken its head. */
        fun saver(create: () -> BotFaceMotion): Saver<BotFaceMotion, Long> =
            Saver(save = { it.shakenFor }, restore = { failure -> create().also { it.shakenFor = failure } })

        private const val NEVER = Long.MIN_VALUE
        private const val UNKNOWN_TIME = 0L
        private const val NANOS_PER_MS = 1_000_000L
        private const val NANOS_PER_SECOND = 1_000_000_000L

        /** Frame times wander a little around the pace of the screen. */
        private const val FRAME_SLACK_NANOS = 1_500_000L

        /** Direct touch keeps the motion this long after the last input. */
        private const val TOUCH_HOLD_MS = 3_000L

        /** No state rests this long between two moves. */
        private const val SETTLED_MS = 120_000.0

        /** An idle face that nobody touched and that has no news rests after this long (iOS #7744 parity). */
        internal const val IDLE_LIMIT_MS = 60_000.0
        private const val INDEFINITE_REST_MS = Long.MAX_VALUE

        /** The engine counts at most this much motion in one call. */
        private const val LONGEST_STEP_MS = 50.0

        /** 5 s, in which every move is over and the head is at rest. */
        private const val SETTLE_STEPS = 100

        private fun framesEqual(a: BotFaceFrame, b: BotFaceFrame): Boolean =
            a.a == b.a && a.b == b.b && a.c == b.c && a.d == b.d &&
                a.tx == b.tx && a.ty == b.ty && a.lift == b.lift &&
                a.opacity.contentEquals(b.opacity) &&
                a.firstContour.contentEquals(b.firstContour) &&
                a.contours.contentEquals(b.contours) &&
                a.points.contentEquals(b.points) &&
                a.ends.contentEquals(b.ends)
    }
}

/** Lets a screen talk to the face on it: where to look, and a nod for a message that was sent. A still face does not nod. */
@Stable
internal class BotFaceCues {
    internal var face: BotFaceMotion? = null

    fun lookAt(x: Float, y: Float, holdMs: Long) { face?.lookAt(x, y, holdMs) }
    fun play(move: BotFaceMove) { face?.play(move) }
}
