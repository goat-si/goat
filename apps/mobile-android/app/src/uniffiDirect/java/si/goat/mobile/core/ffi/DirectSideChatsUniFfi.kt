package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiLastSideChat
import expo.modules.goatpenrs.core.FfiSideChatCard
import expo.modules.goatpenrs.core.isEmptySideChatPage
import expo.modules.goatpenrs.core.resumeSideChat
import expo.modules.goatpenrs.core.sideChatPageJson

/** side_chats_ffi.rs through the generated bindings. */
internal object DirectSideChatsUniFfi : SideChatsFfi {
    override fun resume(parentId: String, machine: String, cards: List<RustSideChatCard>, last: RustLastSideChat?): String? = resumeSideChat(
        parentId, machine,
        cards.map { FfiSideChatCard(it.id, it.machine, it.sideChatOf, it.isArchived, it.hasConversation, it.createdMs) },
        last?.let { FfiLastSideChat(it.id, it.hadCard) },
    )

    override fun pageJson(parentId: String, nodeId: String?, before: String?): String = sideChatPageJson(parentId, nodeId, before)
    override fun isEmptyPage(errorMessage: String): Boolean = isEmptySideChatPage(errorMessage)
}
