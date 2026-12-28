package si.goat.mobile.core.ffi

/** A thread card for [SideChatsFfi]. [machine] is the machine that owns the thread, by the same name on every card. */
data class RustSideChatCard(
    val id: String,
    val machine: String,
    val sideChatOf: String?,
    val isArchived: Boolean,
    val hasConversation: Boolean,
    val createdMs: Long?,
    val state: RustSideChatState = RustSideChatState.IDLE,
    val updatedMs: Long? = null,
)

enum class RustSideChatState { IDLE, NEW_ANSWER, FAILED, WORKING, NEEDS_YOU }

/** The side chats a main thread shows, the latest activity first, and the most urgent state among them. */
data class RustShownSideChats(val ids: List<String>, val state: RustSideChatState)

/** The side chat opened last on this phone. [hadCard] is false only for a new one whose card is on the way. */
data class RustLastSideChat(val id: String, val hadCard: Boolean)

/** Kotlin side of side_chats_ffi.rs: DirectSideChatsUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it). */
interface SideChatsFfi {
    /** The id of the side chat to go back to. Null when the app has to start one. */
    fun resume(parentId: String, machine: String, cards: List<RustSideChatCard>, last: RustLastSideChat?): String?

    /** Null when the thread has none to show. */
    fun shown(parentId: String, machine: String, cards: List<RustSideChatCard>, lastId: String?): RustShownSideChats?

    /** `projectPage` for one page of the threads under a main thread, with its side chats. */
    fun pageJson(parentId: String, nodeId: String?, before: String?): String

    /** Whether a refused page says that nothing is under the thread. */
    fun isEmptyPage(errorMessage: String): Boolean
}
