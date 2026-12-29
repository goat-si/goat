package si.goat.mobile.features.threads

import si.goat.mobile.core.ffi.RustSideChatState
import si.goat.mobile.core.models.ThreadSummary

/**
 * The side chats a main thread shows on its status line, the latest activity first. Which ones and in which state is the core's
 * `shown_side_chats`.
 */
data class ThreadSideChats(val chats: List<ThreadSideChat> = emptyList(), val state: RustSideChatState = RustSideChatState.IDLE)

data class ThreadSideChat(val thread: ThreadSummary, val state: RustSideChatState)
