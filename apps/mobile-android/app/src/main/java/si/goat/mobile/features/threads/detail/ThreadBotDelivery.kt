package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.ffi.RustInternalDeliveryInput
import si.goat.mobile.features.threads.ThreadFeedItem

/**
 * [item] as a message of [senderBot], whose own chat is the thread the computer logged as the sender. This phone looked the
 * bot up from that thread, so nothing written in the message can claim to be a bot.
 */
internal fun classifyBotDelivery(item: ThreadFeedItem, senderBot: CrossThreadBot): ThreadInternalDeliveryPresentation? {
    val classifier = ThreadInternalDeliveryClassifier
    val recorded = item.recordedSenderThreadId?.takeIf(String::isNotBlank) ?: return classifier.classify(item)
    // A worker's result is about the worker, whoever passed it on.
    if (ThreadChildResult.parse(item.body) != null) return classifier.classify(item)
    val input = RustInternalDeliveryInput(
        text = item.body,
        messageId = item.id,
        createdBy = "agent",
        senderThreadId = recorded,
        creationSource = "mcp",
        senderBotId = senderBot.botId,
        senderBotName = senderBot.name,
    )
    return classifier.classifyWithRust(input)?.let(classifier::mapRustClassification)
}
