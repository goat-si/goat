package si.goat.mobile.core.ffi

/** A thread card for [SideChatsFfi]. [machine] is the machine that owns the thread, by the same name on every card. */
data class RustSideChatCard(
    val id: String,
    val machine: String,
    val sideChatOf: String?,
    val isArchived: Boolean,
    val hasConversation: Boolean,
    val createdMs: Long?,
)

/** The side chat opened last on this phone, and whether its card was here before. */
data class RustLastSideChat(val id: String, val hadCard: Boolean)

/** Kotlin side of side_chats_ffi.rs: DirectSideChatsUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it). */
interface SideChatsFfi {
    /** The id of the side chat to go back to. Null when the app has to start one. */
    fun resume(parentId: String, machine: String, cards: List<RustSideChatCard>, last: RustLastSideChat?): String?
}
