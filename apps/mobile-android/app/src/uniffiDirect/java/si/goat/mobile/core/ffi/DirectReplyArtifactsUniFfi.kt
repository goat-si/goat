package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiReplyArtifactEntry
import expo.modules.goatpenrs.core.placeReplyArtifacts

/** reply_artifacts_ffi.rs through the generated bindings. */
internal object DirectReplyArtifactsUniFfi : ReplyArtifactsFfi {
    override fun place(entries: List<RustReplyArtifactEntry>): List<RustReplyArtifactCard> = placeReplyArtifacts(
        entries.map { entry ->
            when (entry) {
                is RustReplyArtifactEntry.Reply -> FfiReplyArtifactEntry.Reply(entry.id, entry.runId, entry.markdown)
                is RustReplyArtifactEntry.Call -> FfiReplyArtifactEntry.Call(entry.id, entry.runId, entry.toolName, entry.inputJson, entry.outputJson)
            }
        },
    ).map { RustReplyArtifactCard(it.anchorId, it.artifactId, it.title, it.kind, it.version, it.host) }
}
