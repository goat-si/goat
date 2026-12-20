package si.goat.mobile.features.goatbotfull

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun GoatBotDayStampRow(label: String) {
    val colors = GoatTheme.colors
    Text(
        text = label,
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
        textAlign = TextAlign.Center,
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 16.dp),
    )
}

@Composable
internal fun GoatBotProseRow(
    text: String,
    botName: String,
    tone: GoatBotBotTone,
    proactive: Boolean,
    position: GoatBotGroupPosition,
    isMember: Boolean = false,
    avatar: String = "",
    avatarColor: String? = null,
    avatarImageUrl: String? = null,
    avatarCrop: String? = null,
    loadAvatarImage: (suspend (String) -> ByteArray?)? = null,
    visualScopeId: String? = null,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.Start,
    ) {
        if (proactive && (position == GoatBotGroupPosition.FIRST || position == GoatBotGroupPosition.SINGLE)) {
            Row(
                modifier = Modifier.padding(bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                GoatBotFaceMark(
                    size = 20.dp,
                    botName = botName,
                    isMember = isMember,
                    avatar = avatar,
                    avatarColor = avatarColor,
                    avatarImageUrl = avatarImageUrl,
                    avatarCrop = avatarCrop,
                    loadAvatarImage = loadAvatarImage,
                )
                Text(
                    text = "$botName · Update",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (tone == GoatBotBotTone.FAILURE) {
            Text(
                text = text,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.danger,
                textAlign = TextAlign.Start,
                modifier = Modifier
                    .fillMaxWidth()
                    .semantics { contentDescription = "$botName: $text" },
            )
        } else {
            RichMarkdownDocument(
                markdown = text,
                visualScopeId = visualScopeId,
                modifier = Modifier
                    .fillMaxWidth()
                    .semantics { contentDescription = "$botName: $text" },
            )
        }
    }
}

@Composable
internal fun GoatBotUserBubble(
    entry: GoatBotEntry.User,
    botName: String,
    showReceipt: Boolean,
) {
    val colors = GoatTheme.colors
    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        val bubbleMaxWidth = maxWidth * 0.8f
        Column(
            modifier = Modifier.fillMaxWidth(),
            horizontalAlignment = Alignment.End,
        ) {
            Text(
                text = entry.text,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                modifier = Modifier
                    .widthIn(max = bubbleMaxWidth)
                .clip(RoundedCornerShape(18.dp))
                .background(colors.groupedCard, RoundedCornerShape(18.dp))
                    .padding(horizontal = 14.dp, vertical = 9.dp)
                    .semantics { contentDescription = "You: " + entry.text },
            )
            if (showReceipt) {
                val receipt = entry.delivery.receiptLabel(botName, entry.readTimeLabel)
                if (!receipt.isNullOrBlank()) {
                    Text(
                        text = receipt,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.End,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(top = 4.dp),
                    )
                }
            }
            if (entry.delivery == GoatBotDelivery.FAILED) {
                Text(
                    text = GoatBotFailureReason.captionOrMissing(entry.failureReason),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                    textAlign = TextAlign.End,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 4.dp),
                )
            }
        }
    }
}

@Composable
internal fun GoatBotEventRow(text: String) {
    if (text.isBlank()) return
    val colors = GoatTheme.colors
    Text(
        text = text,
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
        textAlign = TextAlign.Center,
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp),
    )
}

@Composable
fun GoatBotArtifactRow(
    title: String,
    version: Int?,
    /** Opens the artifact; null leaves the row inert (its viewer is not registered). */
    onClick: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .semantics { contentDescription = if (onClick != null) "Open artifact " + title else title }
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.Description,
            contentDescription = null,
            tint = colors.foreground,
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foreground,
            )
            if (version != null) {
                Text(
                    text = "Version " + version,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}
