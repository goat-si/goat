package si.goat.mobile.core.ffi

/**
 * Stands in for cross_thread_ffi.rs on a JVM without the Rust library. An app never contains it. CrossThreadGoldenVectorsTest holds it
 * to the golden vectors of the core.
 */
internal object DirectCrossThreadUniFfi : CrossThreadFfi {
    override fun collectCrossThreadTargets(entries: List<RustCrossThreadFeedEntry>): List<RustTurnThreadTarget> = TurnThreadsStandIn.collect(entries)
    override fun feedThreadTitles(entries: List<RustCrossThreadFeedEntry>): RustFeedThreadTitles = FeedThreadTitlesStandIn(entries)
    override fun readTypedBotAddress(text: String, bots: List<RustAddressableBot>, currentBotId: String?, otherNames: List<String>) =
        BotAddressStandIn.read(text, bots, currentBotId, otherNames)
    override fun findAddressedBot(handle: String, bots: List<RustAddressableBot>) = BotAddressStandIn.addressed(handle, bots).singleOrNull()
    override fun koreanAddress(text: String) = BotAddressStandIn.korean(text)
    override fun formatBotHandle(name: String, botId: String) = BotAddressStandIn.handle(name, botId)

    override fun botMentionAliases(query: String, name: String, botId: String): List<String> {
        val handle = formatBotHandle(name, botId)
        val particle = koreanAddress(query.trim())?.particle
        val withParticle = if (particle == null) emptyList() else listOf(name.trim(), handle).filter { it.isNotEmpty() }.map { it + particle }
        return (listOf(handle) + withParticle).distinct() - name.trim()
    }

    override fun botChatContextRecord(botId: String, name: String, chatThreadId: String): RustComposerContextRecordInput {
        val id = botId.trim().substringAfter("::")
        val label = name.trim().ifEmpty { id }
        return RustComposerContextRecordInput(
            RustComposerContextRecordKind.THREAD, "thr_$chatThreadId", chatThreadId, label = label, alwaysAttach = false, botId = id, botName = label,
        )
    }

    override fun botRecipientContextRecord(botId: String, name: String): RustComposerContextRecordInput {
        val id = botId.trim().substringAfter("::")
        return RustComposerContextRecordInput(RustComposerContextRecordKind.BOT, "bot-target", id, label = name.trim().ifEmpty { id }, alwaysAttach = true)
    }
}
