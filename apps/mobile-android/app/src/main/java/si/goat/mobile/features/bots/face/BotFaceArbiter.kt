package si.goat.mobile.features.bots.face

/** Where a face sits. The screen's one motion goes to the higher rank when the states weigh the same. */
enum class BotFacePlace(internal val rank: Int, internal val takesTaps: Boolean = false) {
    /** Never moves: shape tiles and small marks. */
    STILL(0),

    /** A row or a tile that opens the bot. */
    LIST(1),

    /** The chat header, a button that opens the bot's home. */
    HEADER(2),

    /** A large face that nothing else answers for. */
    HERO(3, takesTaps = true),

    /** The large face of an editor. It moves whenever it is on screen. */
    PREVIEW(PREVIEW_RANK, takesTaps = true),
}

private const val PREVIEW_RANK = 1_000

/** `faceMotionStatePriority`: work beats attention, and attention beats a face at rest. A failed face asks for one shake. */
internal val BotFaceState.motionPriority: Int
    get() = when (this) {
        BotFaceState.READING, BotFaceState.WORKING -> 3
        BotFaceState.WAITING, BotFaceState.FINISHED, BotFaceState.FAILED -> 2
        BotFaceState.IDLE, BotFaceState.SLEEPING -> 1
        BotFaceState.CONNECTING -> 0
    }

/**
 * One moving face per screen (`createFaceMotionArbiter`, `BotFaceMotionArbiter`): the face the person touches, then the
 * highest rank, then the work that started last, then the face that asked last. UI thread only.
 */
internal class BotFaceArbiter {
    interface Face {
        fun onMotionGranted()
        fun onMotionTaken()
    }

    private class Claim(val rank: Int, val since: Long, val order: Long)

    /** The engine of the face that moved last, [by] whom it was used and when its clock stopped. */
    class Kept(val engine: BotFaceEngine, val rig: String, val seed: String, val by: Face, val stoppedNanos: Long)

    private val claims = LinkedHashMap<Face, Claim>()
    private var touched: Face? = null
    private var order = 0L
    private var kept: Kept? = null

    var owner: Face? = null
        private set

    fun claim(face: Face, state: BotFaceState, place: BotFacePlace, sinceMs: Long?) {
        val rank = state.motionPriority * 10 + place.rank
        val since = sinceMs ?: Long.MIN_VALUE
        // Asking for the same again is not a newer claim.
        claims[face]?.let { if (it.rank == rank && it.since == since) return }
        order += 1
        claims[face] = Claim(rank, since, order)
        settle()
    }

    fun release(face: Face) {
        if (touched === face) touched = null
        claims.remove(face)
        settle()
    }

    /** The face is gone, and the engine it used last with it, unless another place of the same bot moves on with it. */
    fun leave(face: Face) {
        release(face)
        kept?.takeIf { it.by === face }?.let {
            kept = null
            it.engine.close()
        }
    }

    /**
     * An engine knows when its bot last turned all the way round and which moves it has shown. A face that stops leaves it
     * here, so it does not play the same again when it comes back. The screen has one engine, moving or kept.
     */
    fun keep(stopped: Kept) {
        kept?.engine?.close()
        kept = stopped
    }

    /** The kept engine when it is this bot's. Another bot starts its own, so the kept one is closed. */
    fun takeKept(rig: String, seed: String): Kept? {
        val last = kept ?: return null
        kept = null
        if (last.rig == rig && last.seed == seed) return last
        last.engine.close()
        return null
    }

    /** The person touches this face now. It keeps the motion until [endTouch]. */
    fun touch(face: Face) {
        if (face !in claims) return
        touched = face
        settle()
    }

    fun endTouch(face: Face) {
        if (touched !== face) return
        touched = null
        settle()
    }

    private fun settle() {
        val next = touched ?: claims.entries.maxWithOrNull(
            compareBy({ it.value.rank }, { it.value.since }, { it.value.order }),
        )?.key
        val last = owner
        if (next === last) return
        owner = next
        last?.onMotionTaken()
        next?.onMotionGranted()
    }

    companion object {
        /** One app window is one screen. */
        val screen = BotFaceArbiter()
    }
}
