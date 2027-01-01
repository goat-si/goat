package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.threads.ThreadFeedItem

/** The bots this feed can name, on the computer its thread runs on. */
@Composable
internal fun rememberCrossThreadBotSource(actions: ThreadFeedActions): CrossThreadBotSource =
    remember(actions.workspaceFlow, actions.metadataFlow, actions.currentEnvironmentId, actions.currentMachine) {
        CrossThreadBotSource(actions.workspaceFlow, actions.metadataFlow, actions.currentEnvironmentId, actions.currentMachine)
    }

/** A message another thread sent into this one: a bot's shows the bot, any other thread's its title. */
@Composable
internal fun ThreadDeliveryRow(
    item: ThreadFeedItem,
    notice: ThreadInternalDeliveryPresentation,
    childResult: ThreadChildResult?,
    sourceTitles: Map<String, String>,
    actions: ThreadFeedActions,
    onCopy: (String) -> Unit,
) {
    // Only the sender the computer logged says who wrote it. The note in the text is words anyone could type.
    val sender = item.recordedSenderThreadId.takeIf { childResult == null && notice.kind == ThreadInternalDeliveryKind.CROSS_THREAD }
    val bot = rememberCrossThreadBot(sender, machine = null, source = rememberCrossThreadBotSource(actions))
    if (bot != null) {
        val said = remember(item.id, item.body, bot) { classifyBotDelivery(item, bot) } ?: notice
        val open = actions.onOpenThread
        CrossThreadRow(
            key = item.id,
            bot = bot,
            preview = crossThreadPreview(said.body),
            status = item.attachments.size.takeIf { it > 0 }?.let { stringResource(R.string.b27_cross_thread_attachments, it) },
            onOpen = crossThreadOpen(bot, sender, actions.onOpenBot, open),
        ) {
            if (said.body.isNotBlank()) {
                MarkdownMessageBody(said.body, onCopyCode = onCopy, onOpenThreadLink = open, inCardContainer = true)
            }
            if (item.attachments.isNotEmpty()) ThreadAttachmentStrip(item.attachments)
        }
        return
    }
    val presentation = childResult?.let { childResultPresentation(it, notice) } ?: notice
    ThreadInternalDeliveryCard(
        id = item.id,
        presentation = presentation,
        isChildResult = childResult != null || item.body.trimStart().startsWith("[child thread "),
        timestampLabel = item.timestampLabel,
        attachments = item.attachments,
        onCopy = onCopy,
        onOpenThreadLink = actions.onOpenThread,
        workspaceFlow = actions.workspaceFlow,
        currentEnvironmentId = actions.currentEnvironmentId,
        resolveSource = actions.resolveDeliverySource,
        feedTitle = sourceTitles[presentation.senderThreadId],
    )
}
