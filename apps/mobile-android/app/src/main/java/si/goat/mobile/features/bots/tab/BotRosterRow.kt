package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance

/** From this text scale on, one line holds too little of a name or preview. */
private const val TWO_LINE_TEXT_SCALE = 1.25f

/** A size of the bot list at the person's Text Size (Settings > Appearance). [base] is its size at the default setting. */
@Composable
@ReadOnlyComposable
internal fun rosterTextSize(base: Int): TextUnit = LocalGoatTextAppearance.current.text(TextStyle(fontSize = base.sp)).fontSize

@Composable
@ReadOnlyComposable
internal fun rosterTextLines(): Int = if (rosterTextScale() >= TWO_LINE_TEXT_SCALE) 2 else 1

/** The app's Text Size and the phone's font size together. */
@Composable
@ReadOnlyComposable
internal fun rosterTextScale(): Float = LocalGoatTextAppearance.current.textScale * LocalDensity.current.fontScale

/** One bot below the pinned ones, with text that follows Text Size. Like a thread row it has no arrow. [tap] opens it. */
@Composable
internal fun BotRosterRow(
    name: String,
    subtitle: String,
    openLabel: String,
    needsYou: Boolean,
    working: Boolean,
    tap: Modifier,
    avatar: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = 64.dp).then(tap)
            .semantics(mergeDescendants = true) { contentDescription = openLabel }
            .padding(horizontal = 20.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        avatar()
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                name, fontSize = rosterTextSize(16), fontWeight = FontWeight.SemiBold, color = colors.foreground,
                maxLines = rosterTextLines(), overflow = TextOverflow.Ellipsis,
            )
            BotRosterStatus(subtitle, needsYou, working)
        }
    }
}

@Composable
private fun BotRosterStatus(text: String, needsYou: Boolean, working: Boolean) {
    val colors = GoatTheme.colors
    if (!needsYou && !working) {
        Text(
            text, fontSize = rosterTextSize(13), color = colors.foregroundMuted,
            maxLines = rosterTextLines(), overflow = TextOverflow.Ellipsis,
        )
        return
    }
    Row(
        Modifier.clip(CircleShape).background(colors.groupedCard).border(1.dp, colors.border, CircleShape)
            .padding(horizontal = 10.dp, vertical = 3.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(if (needsYou) colors.attention else colors.statusOnline))
        Text(
            text, fontSize = rosterTextSize(13), color = if (needsYou) colors.foreground else colors.foregroundMuted,
            fontWeight = if (needsYou) FontWeight.Medium else FontWeight.Normal, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}
