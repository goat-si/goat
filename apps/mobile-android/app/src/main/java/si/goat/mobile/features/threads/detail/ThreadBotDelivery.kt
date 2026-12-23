package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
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
    (classifier.classifyDeliveryOverride?.invoke(input) ?: DirectWave19RoutingAndDeliveryUniFfi.classifyInternalDelivery(input))
        ?.let { return classifier.mapRustClassification(it) }
    // Without the shared core the same rule applies here: the logged sender counts, the note in the text does not.
    val base = classifier.classify(item) ?: return null
    if (base.kind != ThreadInternalDeliveryKind.CROSS_THREAD) return base
    val body = crossThreadBody(base.body)
    return base.copy(
        senderThreadId = recorded,
        senderMachine = null,
        senderBotId = senderBot.botId,
        senderBotName = senderBot.name,
        senderIsBot = true,
        summary = crossThreadPreview(body),
        body = body,
    )
}
