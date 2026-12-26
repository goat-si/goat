package si.goat.mobile.core.ffi

/** One line of a chat, in the order of the log (reply_artifacts_ffi.rs). */
sealed interface RustReplyArtifactEntry {
    /** A finished reply that the person sees. */
    data class Reply(val id: String, val runId: String?, val markdown: String) : RustReplyArtifactEntry

    /** A finished tool call. Only one that made or changed an artifact gives a card. */
    data class Call(val id: String, val runId: String?, val toolName: String, val inputJson: String, val outputJson: String) : RustReplyArtifactEntry
}

/** An artifact to show under the row [anchorId]: a reply, or the call when no reply of its run follows it. */
data class RustReplyArtifactCard(
    val anchorId: String,
    val artifactId: String,
    val title: String?,
    val kind: String?,
    /** Null opens the latest version. */
    val version: Int?,
    /** The machine a link names. Null is the machine of the chat. */
    val host: String?,
)

/** Implemented by DirectReplyArtifactsUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it). */
interface ReplyArtifactsFfi {
    /** The artifact cards of a chat, in feed order. */
    fun place(entries: List<RustReplyArtifactEntry>): List<RustReplyArtifactCard>
}
