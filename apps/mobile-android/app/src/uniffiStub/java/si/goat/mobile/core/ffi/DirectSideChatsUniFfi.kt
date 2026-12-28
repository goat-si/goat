package si.goat.mobile.core.ffi

/** Stands in for side_chats_ffi.rs on a JVM without the Rust library. An app never contains it. SideChatResumeTest holds it to the vectors of the core. */
internal object DirectSideChatsUniFfi : SideChatsFfi {
    override fun resume(parentId: String, machine: String, cards: List<RustSideChatCard>, last: RustLastSideChat?): String? {
        val parent = parentId.trim().ifEmpty { return null }
        val own = cards.filter { it.machine == machine && it.sideChatOf?.trim() == parent }
        if (last != null) {
            val card = own.firstOrNull { it.id == last.id }
            if (card != null && !card.isArchived) return card.id
            if (card == null && !last.hadCard) return last.id
        }
        return own.filterNot { it.isArchived }
            .maxWithOrNull(compareBy<RustSideChatCard> { it.hasConversation }.thenBy { it.createdMs ?: Long.MIN_VALUE }.thenBy { it.id })?.id
    }
}
