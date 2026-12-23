package si.goat.mobile.features.threads.detail

import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.draw.drawBehind
import si.goat.mobile.features.threads.composer.ComposerReviewComments
import si.goat.mobile.features.threads.composer.ComposerReviewComment
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.material.icons.outlined.RateReview
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.threads.composer.ComposerInlineTokens

/** A thread the message refers to. [link] is what the computer gets, [title] what the person sees. */
internal data class ThreadMentionChip(val link: String, val title: String, val target: String, val isBot: Boolean = false)

/**
 * A draft split into what the person types and the threads it refers to.
 *
 * The draft keeps the references as Markdown links after the text, so saving, sending and context records read them as
 * before. The field only gets [body]: a keyboard, a screen reader and the clipboard never see an address, which a visual
 * transformation alone cannot promise.
 */
internal data class ThreadMentionDraft(val body: String, val chips: List<ThreadMentionChip>, val comments: List<ComposerReviewComment> = emptyList()) {
    val hasChips: Boolean get() = chips.isNotEmpty() || comments.isNotEmpty()

    fun withBody(next: String): String {
        // Text pasted with a reference in it gives that reference to the chips as well.
        val pasted = of(next)
        return compose(pasted.body, chips + pasted.chips, comments + pasted.comments)
    }

    fun without(chip: ThreadMentionChip): String = compose(body, chips - chip, comments)

    fun without(comment: ComposerReviewComment): String = compose(body, chips, comments - comment)

    /** [draft] as a field shows it. The selection and the letters a keyboard is still composing keep their places. */
    fun shownIn(draft: TextFieldValue): TextFieldValue = if (!hasChips) draft else TextFieldValue(
        body, TextRange(draft.selection.start.coerceAtMost(body.length), draft.selection.end.coerceAtMost(body.length)),
        draft.composition?.takeIf { it.max <= body.length },
    )

    fun withBody(typed: TextFieldValue): TextFieldValue = if (!hasChips) typed else typed.copy(text = withBody(typed.text))

    companion object {
        private const val TARGET =
            """thread:[^)\s]{1,2048}|(?:goat|t3)-thread://v1/[^\s)]{1,400}|(?:goat|t3)-context://v1/thread/[^\s)]{1,200}"""
        private val LINK = Regex("""(?<!!)\[((?:\\.|[^\[\]\n\\]){1,4096})\]\(($TARGET)\)""")
        private val FENCE = Regex("""^[ \t>]*(?:`{3,}|~{3,})[ \t]*$""")
        private val PREFIX = Regex("""^(?:Thread|Bot):\s*""")
        private const val BOT_PREFIX = "Bot: "

        fun of(draft: String): ThreadMentionDraft {
            val split = ComposerReviewComments.split(draft)
            return mentionsOf(split.body).copy(comments = split.comments)
        }

        private fun mentionsOf(draft: String): ThreadMentionDraft {
            if ("](" !in draft) return ThreadMentionDraft(draft, emptyList())
            val links = LINK.findAll(draft).toList()
            if (links.isEmpty()) return ThreadMentionDraft(draft, emptyList())
            // A link quoted as code is an example. One whose title holds a code span is still a reference.
            val code = ComposerInlineTokens.codeRanges(draft)
            val chips = LinkedHashMap<String, ThreadMentionChip>()
            val body = StringBuilder(draft.length)
            var cursor = 0
            for (match in links) {
                val start = match.range.first
                val end = match.range.last + 1
                if (code.any { (from, to) -> from <= start && end <= to }) continue
                val target = match.groupValues[2]
                chips.getOrPut(target) { ThreadMentionChip(match.value, titleOf(match.groupValues[1], target), target, match.groupValues[1].startsWith(BOT_PREFIX)) }
                // One space joined the link to the text, so it leaves with the link.
                val spaceBefore = start > cursor && (draft[start - 1] == ' ' || draft[start - 1] == '\n' && endsWithFence(draft.substring(0, start - 1)))
                body.append(draft, cursor, if (spaceBefore) start - 1 else start)
                cursor = if (!spaceBefore && end < draft.length && draft[end] == ' ') end + 1 else end
            }
            if (chips.isEmpty()) return ThreadMentionDraft(draft, emptyList())
            body.append(draft, cursor, draft.length)
            return ThreadMentionDraft(body.toString(), chips.values.toList())
        }

        fun compose(body: String, chips: List<ThreadMentionChip>, comments: List<ComposerReviewComment> = emptyList()): String {
            val links = chips.distinctBy { it.target }.joinToString(" ") { it.link }
            // Words behind a closing fence would keep the code block open.
            val gap = if (endsWithFence(body)) "\n" else " "
            val words = if (links.isEmpty()) body else if (body.isEmpty()) links else body + gap + links
            return ComposerReviewComments.join(words, comments)
        }

        private fun endsWithFence(text: String): Boolean = FENCE.matches(text.substringAfterLast('\n'))

        private fun titleOf(rawLabel: String, target: String): String {
            val label = rawLabel.replace(PREFIX, "").replace("&#91;", "[").replace("&#93;", "]").replace("\\\\", "\\").trim()
            return label.ifEmpty { target.substringAfterLast('/').substringAfterLast(':') }
        }
    }
}

private val ChipRadius = 10.dp
private val ChipInset = 7.dp
private val ChipShape = RoundedCornerShape(ChipRadius)
private val ChipTitleMaxWidth = 220.dp

/** The threads and review comments a message carries, above its text. Each can be taken out again. */
@Composable
internal fun ThreadMentionChipRow(draft: ThreadMentionDraft, enabled: Boolean, onChange: (String) -> Unit) {
    Row(
        modifier = Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (chip in draft.chips) {
            // The label is only words. The face shows when the thread really is a bot's own chat.
            val bot = if (chip.isBot) rememberCrossThreadBot(chip.target.removePrefix("thread:"), null, LocalCrossThreadBotSource.current) else null
            DraftChip(Icons.Outlined.ChatBubbleOutline, chip.title, enabled, bot) { onChange(draft.without(chip)) }
        }
        for (comment in draft.comments) DraftChip(Icons.Outlined.RateReview, comment.title, enabled) { onChange(draft.without(comment)) }
    }
}

@Composable
private fun DraftChip(icon: ImageVector, title: String, enabled: Boolean, bot: CrossThreadBot? = null, onRemove: () -> Unit) {
    val colors = GoatTheme.colors
    // The composer has the fill of a card in the dark, so only an outline that differs from it shows.
    val outline = bubbleColors(colors).border
    Row(
        modifier = Modifier
            .height(GoatLayout.MinTouchTarget)
            // Drawn smaller than it can be touched.
            .drawBehind {
                val inset = ChipInset.toPx()
                val width = GoatLayout.BorderWidth.toPx()
                drawRoundRect(
                    outline, topLeft = Offset(width / 2, inset), size = Size(size.width - width, size.height - 2 * inset),
                    cornerRadius = CornerRadius(ChipRadius.toPx()), style = Stroke(width),
                )
            }
            .padding(start = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (bot != null) {
            CrossThreadBotFace(bot, 16.dp)
        } else {
            Icon(icon, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
        }
        Text(
            title, style = GoatType.Caption, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = ChipTitleMaxWidth),
        )
        IconButton(onClick = onRemove, enabled = enabled, modifier = Modifier.size(GoatLayout.MinTouchTarget)) {
            Icon(
                Icons.Rounded.Close, contentDescription = stringResource(R.string.b25_mention_remove, title),
                tint = colors.foregroundMuted, modifier = Modifier.size(14.dp),
            )
        }
    }
}

/** The review comments of a sent message, each with the place in the code it is about. */
@Composable
internal fun ThreadReviewCommentCards(comments: List<ComposerReviewComment>) {
    val colors = GoatTheme.colors
    for (comment in comments) {
        Column(
            Modifier.fillMaxWidth().border(GoatLayout.BorderWidth, bubbleColors(colors).border, ChipShape).padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(Icons.Outlined.RateReview, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
                Text(comment.title, style = GoatType.Caption, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (comment.text.isNotEmpty()) Text(comment.text, style = GoatType.Body, color = colors.foreground)
        }
    }
}
