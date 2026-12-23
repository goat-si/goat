package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache

private const val FOLD_MAX_CHARS = 500
private const val FOLD_MAX_LINES = 12
private val FoldedHeight = 240.dp
private val FadeHeight = 40.dp
private val VISUAL_FENCES = setOf("live-html", "chart-json", "genui", "interactive-card", "mermaid")

/**
 * RN shouldCollapseGoatBotBubble (GoatBotCollapsibleBubble.tsx:17-27): over 500 characters or 12 lines. A reply with a
 * chart, page, diagram or picture never folds, because the fold would cut it.
 */
internal fun isLongGoatBotReply(text: String): Boolean {
    val trimmed = text.trim()
    if (trimmed.length <= FOLD_MAX_CHARS && trimmed.count { it == '\n' } < FOLD_MAX_LINES) return false
    val document = RichMarkdownBlockCache.getOrParse(text)
    return document.images.isEmpty() &&
        document.blocks.none { it is RichBlock.Fence && it.language in VISUAL_FENCES }
}

/** One reply's fold. [onToggle] is told how many pixels the reply grows when it opens. */
@Immutable
internal class GoatBotReplyFold(val isOpen: Boolean, val onToggle: (grownPx: Int) -> Unit)

/** Which long replies of a chat are open. It outlives the rows, which the list drops while they are off screen. */
@Stable
internal class GoatBotLongReplies(open: List<String> = emptyList()) {
    private val openIds = mutableStateMapOf<String, Boolean>().apply { open.forEach { put(it, true) } }
    private var streamingId: String? = null
    private var replyBeforeStream: String? = null

    fun isOpen(entryId: String): Boolean = openIds[entryId] == true

    fun setOpen(entryId: String, open: Boolean) {
        if (open) openIds[entryId] = true else openIds.remove(entryId)
    }

    /**
     * A reply that finishes while the person reads further up in it stays open, so the text under their eyes does not fold
     * away. Someone at the newest end gets it folded, as in RN.
     */
    fun followStream(streaming: String?, newestReplyId: String?, readsNewestEnd: Boolean) {
        if (streaming != null && streaming != streamingId) {
            streamingId = streaming
            replyBeforeStream = newestReplyId
        }
        if (streamingId == null || newestReplyId == null || newestReplyId == replyBeforeStream) return
        if (!readsNewestEnd) setOpen(newestReplyId, true)
        replyBeforeStream = newestReplyId
        if (streaming == null) streamingId = null
    }

    companion object {
        val Saver = listSaver<GoatBotLongReplies, String>(
            save = { it.openIds.keys.toList() },
            restore = { GoatBotLongReplies(it) },
        )
    }
}

@Composable
internal fun rememberGoatBotLongReplies(conversationKey: String): GoatBotLongReplies =
    rememberSaveable(conversationKey, saver = GoatBotLongReplies.Saver) { GoatBotLongReplies() }

/**
 * Cuts a long reply to [FoldedHeight] with a fade and a Show more button. The reply stays at one place in the tree, so
 * opening it never draws its Markdown anew. Without a [fold] the reply is always shown in full.
 */
@Composable
internal fun GoatBotFoldableReply(
    text: String,
    isStreaming: Boolean,
    surface: Color,
    fold: GoatBotReplyFold?,
    content: @Composable () -> Unit,
) {
    val isLong = fold != null && !isStreaming && remember(text) { isLongGoatBotReply(text) }
    val isFolded = isLong && fold?.isOpen == false
    val fullHeight = remember { IntArray(1) }
    val foldedPx = with(LocalDensity.current) { FoldedHeight.roundToPx() }
    Box(if (isFolded) Modifier.clipToBounds().heightIn(max = FoldedHeight) else Modifier) {
        Box(
            Modifier
                .wrapContentHeight(Alignment.Top, unbounded = isFolded)
                .onSizeChanged { fullHeight[0] = it.height },
        ) { content() }
        if (isFolded) {
            Box(
                Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .height(FadeHeight)
                    .background(Brush.verticalGradient(listOf(surface.copy(alpha = 0f), surface))),
            )
        }
    }
    if (isLong && fold != null) {
        val state = stringResource(if (isFolded) R.string.b22_bot_collapsed else R.string.b22_bot_expanded)
        TextButton(
            onClick = { fold.onToggle((fullHeight[0] - foldedPx).coerceAtLeast(0)) },
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget).semantics { stateDescription = state },
            contentPadding = PaddingValues(horizontal = 4.dp),
            colors = ButtonDefaults.textButtonColors(contentColor = GoatTheme.colors.foregroundMuted),
        ) {
            Text(
                text = stringResource(if (isFolded) R.string.b23_bot_reply_show_more else R.string.b23_bot_reply_show_less),
                style = MaterialTheme.typography.labelLarge,
            )
        }
    }
}
