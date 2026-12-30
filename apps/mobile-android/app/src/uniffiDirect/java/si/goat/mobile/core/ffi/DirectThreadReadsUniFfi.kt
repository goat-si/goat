package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiPriorityLift
import expo.modules.goatpenrs.core.FfiPriorityRow
import expo.modules.goatpenrs.core.FfiReadMark
import expo.modules.goatpenrs.core.FfiReadRoute
import expo.modules.goatpenrs.core.FfiThreadNews
import expo.modules.goatpenrs.core.ReadQueueHandle
import expo.modules.goatpenrs.core.placePriorityRows as nativePlacePriorityRows
import expo.modules.goatpenrs.core.threadsShowUnread

/** thread_reads_ffi.rs through the generated bindings. */
internal object DirectThreadReadsUniFfi : ThreadReadsFfi {
    override fun readQueue(saved: String?): RustReadQueue = NativeReadQueue(ReadQueueHandle(saved))
    override fun showUnread(threads: List<RustThreadNews>): List<Boolean> = threadsShowUnread(
        threads.map { FfiThreadNews(it.cardUnread, it.appliedSeq.coerceAtLeast(0L).toULong(), it.readHere?.coerceAtLeast(0L)?.toULong()) },
    )

    override fun placePriorityRows(rows: List<RustPriorityRow>): List<RustPriorityPlace> = nativePlacePriorityRows(
        rows.map {
            FfiPriorityRow(
                it.key, it.needsPerson, it.isRemoteTask, it.isRunning, it.isUnread, it.launchLift?.let { lift -> FfiPriorityLift.valueOf(lift.name) },
                it.isSettled, it.heldSettled, it.promptedAtMs,
            )
        },
    ).map { RustPriorityPlace(it.row.toInt(), it.rank.toInt()) }
}

private class NativeReadQueue(private val handle: ReadQueueHandle) : RustReadQueue {
    override fun save() = handle.save()
    override fun note(marks: List<RustReadMark>) =
        handle.note(marks.map { FfiReadMark(it.key, toFfi(it.route), it.machineName, it.threadId, it.seq.coerceAtLeast(0L).toULong()) })
    override fun forget(keys: List<String>) = handle.forget(keys)
    override fun forgetHost(hostId: String) = handle.forgetHost(hostId)
    override fun hostReady(hostId: String, connection: String, takesBatches: Boolean, forwardsReads: Boolean) =
        handle.hostReady(hostId, connection, takesBatches, forwardsReads)
    override fun hostGone(hostId: String) = handle.hostGone(hostId)
    override fun machineBack(route: RustReadRoute) = handle.machineBack(toFfi(route))
    override fun machineHeard(route: RustReadRoute, nowMs: Long) = handle.machineHeard(toFfi(route), nowMs.coerceAtLeast(0L).toULong())
    override fun nextCommands() = handle.nextCommands().map { RustReadCommand(it.token.toLong(), it.hostId, it.method, it.isBatch, it.paramsJson) }
    override fun finish(token: Long, isBatch: Boolean, answerJson: String?, errorCode: String?, nowMs: Long) =
        handle.finish(token.toULong(), isBatch, answerJson, errorCode, nowMs.coerceAtLeast(0L).toULong())
            .let { RustReadOutcome(it.read.map(::mark), it.refused.map(::mark)) }
    override fun routes() = handle.routes().mapTo(HashSet()) { RustReadRoute(it.hostId, it.nodeId) }
    override fun waiting() = handle.waiting().associate { it.key to it.seq.toLong() }

    private fun toFfi(route: RustReadRoute) = FfiReadRoute(route.hostId, route.nodeId)
    private fun mark(from: FfiReadMark) =
        RustReadMark(from.key, RustReadRoute(from.route.hostId, from.route.nodeId), from.machineName, from.threadId, from.seq.toLong())
}
