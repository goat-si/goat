package si.goat.mobile.core.media

import si.goat.mobile.features.artifacts.ArtifactParityHost
import java.io.File
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp

/** Optional fast-path implemented by live hosts to stream Pen HTTP media directly into a disk cache sink file. */
internal interface DirectDiskRichMediaHost {
    suspend fun fetchThreadImageToFile(
        environmentId: String,
        threadId: String?,
        source: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>>

    suspend fun fetchThreadAttachmentToFile(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>>
}

/**
 * Thin delegating wrapper over the consolidated per-runtime [LiveGoatRichContentHost] (`P0-19`, `S5-04`).
 *
 * Preserves source compatibility with `LiveGoatCoreClient` (which constructs both `this.richContent`
 * and `surfaces.richContent`) while guaranteeing a single shared optimistic attachment cache,
 * attachment thread lookup table, remote-machine asset router, and MCP App session implementation.
 */
internal class LiveRichContentHost private constructor(
    private val delegate: LiveGoatRichContentHost,
) : GoatRichContentHost by delegate, DirectDiskRichMediaHost by delegate, ArtifactParityHost by delegate {

    constructor(
        runtime: LiveGoatCoreClientRuntime,
        penHttp: LivePenHttp,
    ) : this(LiveGoatRichContentHost.forRuntime(runtime, penHttp))

    fun recordAttachmentThread(environmentId: String, threadId: String, attachmentId: String) {
        delegate.recordAttachmentThread(environmentId, threadId, attachmentId)
    }

    fun cacheOptimisticAttachment(
        environmentId: String,
        threadId: String,
        attachmentId: String,
        name: String,
        mimeType: String,
        bytes: ByteArray,
    ) {
        delegate.cacheOptimisticAttachment(environmentId, threadId, attachmentId, name, mimeType, bytes)
    }
}
