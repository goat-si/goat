package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FeedThreadTitleIndexHandle
import expo.modules.goatpenrs.core.FfiAddressableBot
import expo.modules.goatpenrs.core.FfiComposerContextRecordInput
import expo.modules.goatpenrs.core.FfiCrossThreadFeedEntry
import expo.modules.goatpenrs.core.FfiFeedThreadName
import expo.modules.goatpenrs.core.FfiTypedBotAddress
import expo.modules.goatpenrs.core.botChatContextRecord as nativeBotChatContextRecord
import expo.modules.goatpenrs.core.botMentionAliases as nativeBotMentionAliases
import expo.modules.goatpenrs.core.botRecipientContextRecord as nativeBotRecipientContextRecord
import expo.modules.goatpenrs.core.collectCrossThreadTargets as nativeCollectCrossThreadTargets
import expo.modules.goatpenrs.core.findAddressedBot as nativeFindAddressedBot
import expo.modules.goatpenrs.core.formatBotHandle as nativeFormatBotHandle
import expo.modules.goatpenrs.core.koreanAddress as nativeKoreanAddress
import expo.modules.goatpenrs.core.readTypedBotAddress as nativeReadTypedBotAddress

/** cross_thread_ffi.rs through the generated bindings. */
internal object DirectCrossThreadUniFfi : CrossThreadFfi {
    override fun collectCrossThreadTargets(entries: List<RustCrossThreadFeedEntry>): List<RustTurnThreadTarget> =
        nativeCollectCrossThreadTargets(entries.map(::toFfi)).map(DirectWave20ComposerSubagentMappers::mapTurnThreadTarget)

    override fun feedThreadTitles(entries: List<RustCrossThreadFeedEntry>): RustFeedThreadTitles {
        // The bindings free the index when the answer is no longer reachable.
        val index = FeedThreadTitleIndexHandle(entries.map(::toFfi))
        return RustFeedThreadTitles { threadId, host, nodeId -> index.titleOf(threadId, host, nodeId) }
    }

    override fun readTypedBotAddress(
        text: String,
        bots: List<RustAddressableBot>,
        currentBotId: String?,
        otherNames: List<String>,
    ): RustTypedBotAddress = when (val address = nativeReadTypedBotAddress(text, bots.map(::toFfi), currentBotId, otherNames)) {
        FfiTypedBotAddress.StayInChat -> RustTypedBotAddress.StayInChat
        is FfiTypedBotAddress.Bot -> RustTypedBotAddress.Bot(address.botId, address.name, address.text)
        is FfiTypedBotAddress.Unknown -> RustTypedBotAddress.Unknown(address.handle)
        is FfiTypedBotAddress.Ambiguous -> RustTypedBotAddress.Ambiguous(address.handle)
    }

    override fun findAddressedBot(handle: String, bots: List<RustAddressableBot>): RustAddressableBot? =
        nativeFindAddressedBot(handle, bots.map(::toFfi))?.let { RustAddressableBot(it.botId, it.name) }

    override fun koreanAddress(text: String): RustKoreanAddress? = nativeKoreanAddress(text)?.let { RustKoreanAddress(it.name, it.particle) }

    override fun formatBotHandle(name: String, botId: String): String = nativeFormatBotHandle(name, botId)

    override fun botMentionAliases(query: String, name: String, botId: String): List<String> = nativeBotMentionAliases(query, name, botId)

    override fun botChatContextRecord(botId: String, name: String, chatThreadId: String): RustComposerContextRecordInput =
        fromFfi(nativeBotChatContextRecord(botId, name, chatThreadId))

    override fun botRecipientContextRecord(botId: String, name: String): RustComposerContextRecordInput =
        fromFfi(nativeBotRecipientContextRecord(botId, name))

    private fun toFfi(bot: RustAddressableBot) = FfiAddressableBot(bot.botId, bot.name)

    private fun toFfi(entry: RustCrossThreadFeedEntry): FfiCrossThreadFeedEntry = when (entry) {
        is RustCrossThreadFeedEntry.Item -> FfiCrossThreadFeedEntry.Item(DirectWave20ComposerSubagentMappers.toFfiTurnThreadItemInput(entry.item))
        is RustCrossThreadFeedEntry.HostMessage -> FfiCrossThreadFeedEntry.HostMessage(entry.text)
        is RustCrossThreadFeedEntry.Name -> entry.name.let {
            FfiCrossThreadFeedEntry.Name(FfiFeedThreadName(it.threadId, it.title, it.host, it.nodeId, it.isSenderLabel))
        }
    }

    private fun fromFfi(v: FfiComposerContextRecordInput) = RustComposerContextRecordInput(
        kind = RustComposerContextRecordKind.valueOf(v.kind.name),
        mentionId = v.mentionId,
        primaryId = v.primaryId,
        secondaryId = v.secondaryId,
        label = v.label,
        secondaryLabel = v.secondaryLabel,
        url = v.url,
        browserInstanceId = v.browserInstanceId,
        machineNodeId = v.machineNodeId,
        machineName = v.machineName,
        alwaysAttach = v.alwaysAttach,
        botId = v.botId,
        botName = v.botName,
    )
}
