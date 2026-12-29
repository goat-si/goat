package si.goat.mobile.features.threads

import si.goat.mobile.core.ffi.RustSideChatCard
import si.goat.mobile.core.ffi.RustSideChatState
import si.goat.mobile.core.models.ThreadSummary

/**
 * The side chats a main thread shows on its status line and in its Side Chats sheet, latest activity first.
 * Open side chats come from the core's `shown_side_chats`; archived side chats mirror Rust `archived_side_chats` 1:1.
 */
data class ThreadSideChats(
    val chats: List<ThreadSideChat> = emptyList(),
    val state: RustSideChatState = RustSideChatState.IDLE,
    val archivedChats: List<ThreadSideChat> = emptyList(),
)

data class ThreadSideChat(val thread: ThreadSummary, val state: RustSideChatState)

/** 1:1 Kotlin mirror of `crates/goat2-client-core/src/domains/side_chats.rs::archived_side_chats`. */
internal fun archivedSideChatIds(
    parentId: String,
    machine: String,
    cards: List<RustSideChatCard>,
): List<String> {
    val parent = parentId.trim()
    if (parent.isEmpty()) return emptyList()
    return cards
        .asSequence()
        .filter { card ->
            card.isArchived &&
                card.machine == machine &&
                card.sideChatOf?.trim() == parent
        }
        .sortedWith(
            compareByDescending<RustSideChatCard> { maxOf(it.updatedMs ?: Long.MIN_VALUE, it.createdMs ?: Long.MIN_VALUE) }
                .thenByDescending { it.createdMs ?: Long.MIN_VALUE }
                .thenByDescending { it.id },
        )
        .map { it.id }
        .toList()
}
