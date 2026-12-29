package si.goat.mobile.core.ffi

/**
 * Kotlin side of thread_reads_ffi.rs: reads that wait for their computers, and the rows of Priority. Implemented by DirectThreadReadsUniFfi in src/uniffiDirect (the Rust
 * library) and src/uniffiStub (a JVM without it).
 */
interface ThreadReadsFfi {
    /** [saved] is what [RustReadQueue.save] gave. */
    fun readQueue(saved: String?): RustReadQueue

    /** Whether each thread shows as unread while reads of this phone wait. Asked once for a list. */
    fun showUnread(threads: List<RustThreadNews>): List<Boolean>

    /** The rows that Priority shows, in its order. Asked once for a list. */
    fun placePriorityRows(rows: List<RustPriorityRow>): List<RustPriorityPlace>
}

/** What a row lifts from the threads it started. */
enum class RustPriorityLift { APPROVAL, INPUT, WORKING, UNSEEN }

/** What decides whether a thread shows as unread. [readHere] is how far its waiting read reaches. */
data class RustThreadNews(val cardUnread: Boolean, val appliedSeq: Long, val readHere: Long?)

/** What gives a row its place. Snoozed, pinned and archived rows are left out before. */
data class RustPriorityRow(
    val key: String,
    val needsPerson: Boolean = false,
    val isRemoteTask: Boolean = false,
    val isRunning: Boolean = false,
    /** Unread or woke. */
    val isUnread: Boolean = false,
    val launchLift: RustPriorityLift? = null,
    val isSettled: Boolean = false,
    /** Whether the row was settled when Priority last showed it. Null when it did not show it, or let it go. */
    val heldSettled: Boolean? = null,
    val promptedAtMs: Long = 0L,
)

/** Whether anything can give the row a place. The core is asked about these only, so a long list stays cheap. */
internal val RustPriorityRow.hasReason: Boolean
    get() = needsPerson || isRunning || isUnread || launchLift != null || heldSettled != null

/** The place of a row in the list that was asked about, and its rank: 0 needs the person, 1 works, 2 has news or is held. */
data class RustPriorityPlace(val row: Int, val rank: Int)

/** The paired host [hostId], and the linked machine behind it that owns the threads. */
data class RustReadRoute(val hostId: String, val nodeId: String?)

data class RustReadMark(val key: String, val route: RustReadRoute, val machineName: String?, val threadId: String, val seq: Long)

data class RustReadCommand(val token: Long, val hostId: String, val method: String, val isBatch: Boolean, val paramsJson: String)

data class RustReadOutcome(val read: List<RustReadMark>, val refused: List<RustReadMark>)

interface RustReadQueue {
    fun save(): String

    /** Gives back the threads that could not be kept. */
    fun note(marks: List<RustReadMark>): List<String>

    /** The person marked these unread. */
    fun forget(keys: List<String>)
    fun forgetHost(hostId: String)
    fun hostReady(hostId: String, connection: String, takesBatches: Boolean, forwardsReads: Boolean)
    fun hostGone(hostId: String)

    /** News of a linked machine. True when reads can go out that could not before. */
    fun machineBack(route: RustReadRoute): Boolean
    fun machineHeard(route: RustReadRoute, nowMs: Long): Boolean
    fun nextCommands(): List<RustReadCommand>

    /** The answer of a command as its host gave it, or the code of its failure. Neither when no answer came. */
    fun finish(token: Long, isBatch: Boolean, answerJson: String?, errorCode: String?, nowMs: Long): RustReadOutcome
    fun routes(): Set<RustReadRoute>
    fun waiting(): Map<String, Long>
}
