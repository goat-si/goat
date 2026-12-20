package si.goat.mobile.features.liveview.overlay

import java.net.URLDecoder
import java.nio.charset.StandardCharsets
import java.time.Instant
import java.time.OffsetDateTime
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONObject
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.board.BoardRescueClient
import si.goat.mobile.features.threads.board.BoardSummaryMeta
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel

private const val REMOTE_PREFIX = "goat2-remote:"

internal data class Wave11FRemoteTarget(
    val transportEnvironmentId: String?,
    val rawThreadId: String,
    val remoteNodeId: String?,
    val remoteMachineName: String?,
    val machineRefJson: JSONObject?,
)

/**
 * Decodes `HostScopedThreadId` (`envId::threadId`) and `goat2-remote:<urlEncodedNodeId>:<rawThreadId>`
 * into the transport host ID, raw wire `threadId`, and optional `machine: { nodeId, name }`.
 */
internal fun decodeWave11FRemoteTarget(
    threadId: String,
    fallbackEnvironmentId: String? = null,
    hosts: List<HostConnectionSummary> = emptyList(),
): Wave11FRemoteTarget {
    val scoped = HostScopedThreadId.parse(threadId, fallbackEnvironmentId.orEmpty())
    val transportEnv = scoped.environmentId.ifBlank { fallbackEnvironmentId?.trim().orEmpty() }.ifBlank { null }
    val inner = scoped.threadId
    if (inner.startsWith(REMOTE_PREFIX)) {
        val rest = inner.removePrefix(REMOTE_PREFIX)
        val sep = rest.indexOf(':')
        if (sep > 0 && sep < rest.lastIndex) {
            val encodedNode = rest.substring(0, sep)
            val rawTid = rest.substring(sep + 1)
            val decodedNode = runCatching {
                URLDecoder.decode(encodedNode, StandardCharsets.UTF_8.name())
            }.getOrDefault(encodedNode).trim()
            if (decodedNode.isNotEmpty() && rawTid.isNotEmpty()) {
                val hostName = hosts.firstOrNull { it.id == decodedNode }?.name?.trim()?.ifEmpty { null }
                    ?: decodedNode
                val machineRef = JSONObject().put("nodeId", decodedNode).put("name", hostName)
                return Wave11FRemoteTarget(transportEnv, rawTid, decodedNode, hostName, machineRef)
            }
        }
    }
    return Wave11FRemoteTarget(transportEnv, inner, null, null, null)
}

internal fun parseIsoTimestampMs(raw: String?): Long {
    if (raw.isNullOrBlank()) return 0L
    return runCatching { Instant.parse(raw).toEpochMilli() }.getOrElse {
        runCatching { OffsetDateTime.parse(raw).toInstant().toEpochMilli() }.getOrDefault(0L)
    }
}

internal typealias ParsedBoardSummaryMeta = BoardSummaryMeta

internal fun parseBoardSummaryMeta(obj: JSONObject?): ParsedBoardSummaryMeta? =
    MobileWireBoardProjector.decodeSummaryMeta(obj)

/**
 * Thin compatibility delegate routing legacy callers directly onto [RustProjectedThreadBoardBinding]
 * (backed by `MobileWireBoardProjector`) so zero duplicated Kotlin board JSON parsers remain.
 */
internal class LiveThreadBoardBinding(
    boardId: String,
    coreClient: GoatCoreClient,
    private val target: Wave11FRemoteTarget,
    initialSummary: ParsedBoardSummaryMeta? = null,
    canWriteOverride: Boolean = true,
) : Wave11FBoardBinding {
    private val delegate = RustProjectedThreadBoardBinding(
        boardId = boardId,
        coreClient = coreClient,
        target = target,
        initialSummary = initialSummary,
        canWriteOverride = canWriteOverride,
    )

    override val boardId: String get() = delegate.boardId
    override val canWrite: Boolean get() = delegate.canWrite
    override val summary: StateFlow<Wave11FBoardSummary> get() = delegate.summary
    override val client: ThreadBoardClient get() = delegate.client
    override val rescueClient: BoardRescueClient get() = delegate.rescueClient
    override fun connect(viewModel: ThreadBoardViewModel): AutoCloseable = delegate.connect(viewModel)

    fun onBoardUpdateFrame(frame: JSONObject) {
        val normalized = if (!frame.has("machine") && target.machineRefJson != null) {
            JSONObject(frame.toString()).put("machine", target.machineRefJson)
        } else {
            frame
        }
        delegate.onBoardUpdateFrame(normalized.toString())
    }
    internal fun applySummaryMeta(meta: ParsedBoardSummaryMeta) = delegate.applySummaryMeta(meta)
    suspend fun loadSnapshotOnce(): Boolean = delegate.loadSnapshotOnce()
}
