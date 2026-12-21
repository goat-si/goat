package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiCardQueryCursor
import expo.modules.goatpenrs.core.FfiManagedPassthroughFrame
import expo.modules.goatpenrs.core.FfiManagedPassthroughMode
import expo.modules.goatpenrs.core.FfiManagedSocketCloseEvent
import expo.modules.goatpenrs.core.FfiManagedSocketInfo
import expo.modules.goatpenrs.core.FfiManagedSocketOpenEvent
import expo.modules.goatpenrs.core.FfiManagedSocketOptions
import expo.modules.goatpenrs.core.FfiRootCardsPageQuery
import expo.modules.goatpenrs.core.FfiShellCardsPage
import expo.modules.goatpenrs.core.FfiShellSummary
import expo.modules.goatpenrs.core.ManagedSocketListener
import expo.modules.goatpenrs.core.NativeClientHandle
import expo.modules.goatpenrs.core.defaultManagedSocketOptions as nativeDefaultManagedSocketOptions
import expo.modules.goatpenrs.core.defaultRootCardsPageQuery as nativeDefaultRootCardsPageQuery

/**
 * Compile-time Wave 18-A helpers for `DirectNativeClientUniFfi` (keeps `DirectNativeClientUniFfi.kt`
 * strictly below the 800-line ceiling).
 */
internal object DirectNativeClientWave18Helpers {
    fun defaultManagedSocketOptions(): RustManagedSocketOptions? =
        try {
            val raw = nativeDefaultManagedSocketOptions()
            RustManagedSocketOptions(
                passthroughMode = RustManagedPassthroughMode.valueOf(raw.passthroughMode.name),
                includeSchemaBinary = raw.includeSchemaBinary,
                autoReplyPing = raw.autoReplyPing,
            )
        } catch (_: LinkageError) {
            null
        }

    fun defaultRootCardsPageQuery(): RustRootCardsPageQuery? =
        try {
            val raw = nativeDefaultRootCardsPageQuery()
            RustRootCardsPageQuery(
                environmentId = raw.environmentId,
                projectKey = raw.projectKey,
                parentThreadId = raw.parentThreadId,
                launcherKey = raw.launcherKey,
                rootOnly = raw.rootOnly,
                priorityOnly = raw.priorityOnly,
                needsYou = raw.needsYou,
                running = raw.running,
                archived = raw.archived,
                search = raw.search,
                cursor = raw.cursor?.let(::mapCursor),
                limit = raw.limit.toInt(),
            )
        } catch (_: LinkageError) {
            null
        }

    fun openManagedSocketWithOptions(
        handle: NativeClientHandle,
        environmentId: String,
        options: PenOpenSocketRequest,
        managedOptions: RustManagedSocketOptions,
        listener: RustManagedSocketListener?,
        nowMs: Long,
    ) {
        val ffiOpen = DirectWave19BinaryWsMappers.toFfiOpenOptions(options)
        val ffiManaged = FfiManagedSocketOptions(
            passthroughMode = FfiManagedPassthroughMode.valueOf(managedOptions.passthroughMode.name),
            includeSchemaBinary = managedOptions.includeSchemaBinary,
            autoReplyPing = managedOptions.autoReplyPing,
        )
        val nativeListener = listener?.let { cb ->
            object : ManagedSocketListener {
                override fun onOpen(event: FfiManagedSocketOpenEvent) {
                    cb.onOpen(
                        RustManagedSocketOpenEvent(
                            environmentId = event.environmentId,
                            socketId = event.socketId,
                            generation = event.generation.toLong(),
                            attachmentEpoch = event.attachmentEpoch.toLong(),
                            path = event.path.name,
                        ),
                    )
                }

                override fun onClose(event: FfiManagedSocketCloseEvent) {
                    cb.onClose(
                        RustManagedSocketCloseEvent(
                            environmentId = event.environmentId,
                            socketId = event.socketId,
                            generation = event.generation.toLong(),
                            attachmentEpoch = event.attachmentEpoch.toLong(),
                            code = event.code.toInt(),
                            reason = event.reason,
                            clean = event.clean,
                            refusalReason = event.refusalReason,
                            error = event.error,
                        ),
                    )
                }

                override fun onPassthroughFrame(frame: FfiManagedPassthroughFrame) {
                    cb.onPassthroughFrame(
                        RustManagedPassthroughFrame(
                            environmentId = frame.environmentId,
                            socketId = frame.socketId,
                            generation = frame.generation.toLong(),
                            attachmentEpoch = frame.attachmentEpoch.toLong(),
                            frameType = frame.frameType,
                            rawJson = frame.rawJson,
                        ),
                    )
                }
            }
        }
        handle.openManagedSocketWithOptions(
            environmentId = environmentId,
            options = ffiOpen,
            managedOptions = ffiManaged,
            listener = nativeListener,
            nowMs = nowMs.coerceAtLeast(0L).toULong(),
        )
    }

    fun mapManagedSocketInfo(raw: FfiManagedSocketInfo): RustManagedSocketInfo = RustManagedSocketInfo(
        environmentId = raw.environmentId,
        socketId = raw.socketId,
        generation = raw.generation.toLong(),
        attachmentEpoch = raw.attachmentEpoch.toLong(),
        connected = raw.connected,
        path = raw.path.name,
        closeCode = raw.closeCode?.toInt(),
        closeReason = raw.closeReason,
        clean = raw.clean,
        refusalReason = raw.refusalReason,
        error = raw.error,
        includeSchemaBinary = raw.includeSchemaBinary,
    )

    fun toFfiRootCardsQuery(query: RustRootCardsPageQuery): FfiRootCardsPageQuery = FfiRootCardsPageQuery(
        environmentId = query.environmentId,
        projectKey = query.projectKey,
        parentThreadId = query.parentThreadId,
        launcherKey = query.launcherKey,
        rootOnly = query.rootOnly,
        priorityOnly = query.priorityOnly,
        needsYou = query.needsYou,
        running = query.running,
        archived = query.archived,
        search = query.search,
        cursor = query.cursor?.let { c ->
            FfiCardQueryCursor(
                updatedAtMs = c.updatedAtMs,
                threadId = c.threadId,
                machineId = c.machineId,
                sortRank = c.sortRank?.coerceIn(0, UByte.MAX_VALUE.toInt())?.toUByte(),
            )
        },
        limit = query.limit.coerceAtLeast(0).toUInt(),
    )

    fun mapCardsPage(raw: FfiShellCardsPage): RustShellCardsPage = RustShellCardsPage(
        cards = raw.cards.map(DirectWave19RoutingAndDeliveryMappers::mapShellCardRecord),
        nextCursor = raw.nextCursor?.let(::mapCursor),
        hasMore = raw.hasMore,
    )

    fun mapShellSummary(raw: FfiShellSummary): RustShellSummaryCounts = RustShellSummaryCounts(
        totalCards = raw.totalCards.toLong(),
        archivedCards = raw.archivedCards.toLong(),
        totalRunning = raw.totalRunning.toLong(),
        totalNeedsYou = raw.totalNeedsYou.toLong(),
        machines = raw.machines.map { m ->
            RustMachineCardSummary(
                machineId = m.machineId,
                totalCards = m.totalCards.toLong(),
                archivedCards = m.archivedCards.toLong(),
                runningCards = m.runningCards.toLong(),
                needsYouCards = m.needsYouCards.toLong(),
                latestUpdatedAtMs = m.latestUpdatedAtMs,
                rootCards = m.rootCards.toLong(),
            )
        },
        totalRoots = raw.totalRoots.toLong(),
        launchers = raw.launchers.map { l ->
            RustLauncherCardSummary(
                launcherKey = l.launcherKey,
                totalCards = l.totalCards.toLong(),
                runningCards = l.runningCards.toLong(),
                needsYouCards = l.needsYouCards.toLong(),
                unreadCards = l.unreadCards.toLong(),
                liftRunningCards = l.liftRunningCards.toLong(),
                latestUpdatedAtMs = l.latestUpdatedAtMs,
            )
        },
        projects = raw.projects.map { p ->
            RustProjectRootSummary(
                machineId = p.machineId,
                projectId = p.projectId,
                rootCards = p.rootCards.toLong(),
            )
        },
    )

    private fun mapCursor(c: FfiCardQueryCursor): RustCardQueryCursor = RustCardQueryCursor(
        updatedAtMs = c.updatedAtMs,
        threadId = c.threadId,
        machineId = c.machineId,
        sortRank = c.sortRank?.toInt(),
    )
}
