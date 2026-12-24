package si.goat.mobile.core.ffi

/** Kotlin side of cross_thread_ffi.rs: threads a turn reached, their titles from the loaded feed, and the bot a typed "@name" means. */
data class RustFeedThreadName(
    val threadId: String,
    val title: String?,
    val host: String? = null,
    val nodeId: String? = null,
    /** The title is only what a message calls its sender. A real title goes before it. */
    val isSenderLabel: Boolean = false,
)

/** One loaded feed row, in feed order. */
sealed interface RustCrossThreadFeedEntry {
    data class Item(val item: RustTurnThreadItemInput) : RustCrossThreadFeedEntry

    /** The text of a message the host or an agent wrote. Never a person's message: a person can paste a report header. */
    data class HostMessage(val text: String) : RustCrossThreadFeedEntry
    data class Name(val name: RustFeedThreadName) : RustCrossThreadFeedEntry
}

/** Titles by thread and machine. A thread id that several machines hold has no title until the machine is named. */
fun interface RustFeedThreadTitles {
    fun titleOf(threadId: String, host: String?, nodeId: String?): String?
}

data class RustAddressableBot(val botId: String, val name: String)

data class RustKoreanAddress(val name: String, val particle: String)

/** Who a hand-typed message is written to. [Unknown] and [Ambiguous] must not be sent: the wrong bot would read them. */
sealed interface RustTypedBotAddress {
    data object StayInChat : RustTypedBotAddress
    data class Bot(val botId: String, val name: String, val text: String) : RustTypedBotAddress
    data class Unknown(val handle: String) : RustTypedBotAddress
    data class Ambiguous(val handle: String) : RustTypedBotAddress
}

/** Implemented by DirectCrossThreadUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it). */
interface CrossThreadFfi {
    fun collectCrossThreadTargets(entries: List<RustCrossThreadFeedEntry>): List<RustTurnThreadTarget>
    fun feedThreadTitles(entries: List<RustCrossThreadFeedEntry>): RustFeedThreadTitles
    fun readTypedBotAddress(text: String, bots: List<RustAddressableBot>, currentBotId: String?, otherNames: List<String>): RustTypedBotAddress

    /** The one bot a handle names, with or without "@" and a "to" particle. Null when several have the name. */
    fun findAddressedBot(handle: String, bots: List<RustAddressableBot>): RustAddressableBot?
    fun koreanAddress(text: String): RustKoreanAddress?
    fun formatBotHandle(name: String, botId: String): String
    fun botMentionAliases(query: String, name: String, botId: String): List<String>
    fun botChatContextRecord(botId: String, name: String, chatThreadId: String): RustComposerContextRecordInput
    fun botRecipientContextRecord(botId: String, name: String): RustComposerContextRecordInput
}
