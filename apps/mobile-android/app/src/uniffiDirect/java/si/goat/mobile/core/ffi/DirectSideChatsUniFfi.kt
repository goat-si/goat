package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiLastSideChat
import expo.modules.goatpenrs.core.FfiSideChatCard
import expo.modules.goatpenrs.core.FfiSideChatState
import expo.modules.goatpenrs.core.isEmptySideChatPage
import expo.modules.goatpenrs.core.resumeSideChat
import expo.modules.goatpenrs.core.shownSideChats
import expo.modules.goatpenrs.core.sideChatPageJson

/** side_chats_ffi.rs through the generated bindings. */
internal object DirectSideChatsUniFfi : SideChatsFfi {
    override fun resume(parentId: String, machine: String, cards: List<RustSideChatCard>, last: RustLastSideChat?): String? = resumeSideChat(
        parentId, machine,
        cards.map(::card),
        last?.let { FfiLastSideChat(it.id, it.hadCard) },
    )

    override fun shown(parentId: String, machine: String, cards: List<RustSideChatCard>, lastId: String?): RustShownSideChats? =
        shownSideChats(parentId, machine, cards.map(::card), lastId)?.let { RustShownSideChats(it.ids, RustSideChatState.valueOf(it.state.name)) }

    private fun card(card: RustSideChatCard) = FfiSideChatCard(
        card.id, card.machine, card.sideChatOf, card.isArchived, card.hasConversation, card.createdMs, FfiSideChatState.valueOf(card.state.name), card.updatedMs,
    )

    override fun pageJson(parentId: String, nodeId: String?, before: String?): String = sideChatPageJson(parentId, nodeId, before)
    override fun isEmptyPage(errorMessage: String): Boolean = isEmptySideChatPage(errorMessage)
}
