package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val CROSS_THREAD_SHAPE = RoundedCornerShape(10.dp)
private val CROSS_THREAD_FACE = 24.dp

/**
 * One calm row for a message to or from a bot: its still face and name, one line of what was said, and the message itself
 * below when opened (`apps/web/src/timeline/CrossThreadRow.tsx`). Tapping the row opens the text, the arrow opens the
 * bot's chat. Only a resolved bot gets this row, so a bot and a working thread never look alike.
 */
@Composable
internal fun CrossThreadRow(
    key: String,
    bot: CrossThreadBot,
    preview: String,
    onOpen: (() -> Unit)?,
    modifier: Modifier = Modifier,
    /** What the row says in place of the name, such as "Sent to Ops". */
    title: String = bot.name,
    /** The other computer the bot lives on, by name. */
    machine: String? = null,
    /** Neutral words at the end of the row, such as "Needs you". */
    status: String? = null,
    /** Find leads to a word in the message, so it opens. */
    isFound: Boolean = false,
    body: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(key) { mutableStateOf(false) }
    LaunchedEffect(isFound) { if (isFound) expanded = true }
    val state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed)
    val openLabel = stringResource(R.string.b23t_open_thread, bot.name)
    val spoken = listOfNotNull(title, machine, preview.takeIf { it.isNotBlank() }, status).joinToString(", ")
    Surface(
        shape = CROSS_THREAD_SHAPE,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth().testTag("cross-thread-bot-$key"),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button) { expanded = !expanded }
                        .semantics(mergeDescendants = true) {
                            contentDescription = spoken
                            stateDescription = state
                        }
                        .padding(start = 12.dp, end = 4.dp, top = 9.dp, bottom = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    CrossThreadBotFace(bot, CROSS_THREAD_FACE)
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(
                                text = title,
                                style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                            if (!machine.isNullOrBlank()) {
                                Text(
                                    text = "· $machine",
                                    style = ThreadWorkLogMetrics.ProseNoteStyle,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f, fill = false),
                                )
                            }
                        }
                        if (preview.isNotBlank()) {
                            Text(
                                text = preview,
                                style = ThreadWorkLogMetrics.ProseNoteStyle,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    if (!status.isNullOrBlank()) {
                        Text(text = status, style = ThreadWorkLogMetrics.ProseNoteStyle, color = colors.foregroundMuted, maxLines = 1)
                    }
                    Icon(
                        imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
                if (onOpen != null) {
                    Box(
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .clip(CircleShape)
                            .testTag("cross-thread-open-$key")
                            .clickable(role = Role.Button, onClick = onOpen)
                            .semantics { contentDescription = openLabel },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }
            if (expanded) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, bottom = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) { body() }
            }
        }
    }
}
