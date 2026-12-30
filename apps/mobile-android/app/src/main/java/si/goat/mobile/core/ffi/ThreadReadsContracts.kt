package si.goat.mobile.core.ffi

/**
 * Kotlin side of thread_reads_ffi.rs: reads that wait for their computers. Implemented by DirectThreadReadsUniFfi in src/uniffiDirect (the Rust
 * library) and src/uniffiStub (a JVM without it).
 */
interface ThreadReadsFfi {
    /** [saved] is what [RustReadQueue.save] gave. */
    fun readQueue(saved: String?): RustReadQueue

    /** Whether each thread shows as unread while reads of this phone wait. Asked once for a list. */
    fun showUnread(threads: List<RustThreadNews>): List<Boolean>
}

/** What decides whether a thread shows as unread. [readHere] is how far its waiting read reaches. */
data class RustThreadNews(val cardUnread: Boolean, val appliedSeq: Long, val readHere: Long?)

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
