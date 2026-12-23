package si.goat.mobile.designsystem.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.clickable
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import si.goat.mobile.designsystem.theme.readerTextStyle

/** One size for every filter chip, so chips from different lists line up in one strip. */
object GoatPillSpec {
    /** The pill a person sees. It grows with the text size. */
    val MinHeight: Dp = 34.dp
    val HorizontalPadding: Dp = 12.dp
    val VerticalPadding: Dp = 6.dp
    val IconSize: Dp = 14.dp
    val Gap: Dp = 6.dp
    val StripGap: Dp = 8.dp
}

internal const val GOAT_PILL_TAG = "goat-pill"

/** What a chip draws its parts with. Being selected changes these and never the size. */
data class GoatPillColors(val content: Color, val muted: Color, val attention: Color)

/**
 * The capsule behind every filter chip: a 34 dp pill in a transparent touch box of 48 dp.
 * [accessibilityLabel] replaces what a screen reader would read from the parts.
 */
@Composable
fun GoatPillChip(
    selected: Boolean,
    onClick: (() -> Unit)?,
    modifier: Modifier = Modifier,
    accessibilityLabel: String? = null,
    enabled: Boolean = true,
    role: Role = Role.Button,
    content: @Composable RowScope.(GoatPillColors) -> Unit,
) {
    val colors = GoatTheme.colors
    val parts = if (selected) {
        GoatPillColors(colors.onPrimary, colors.onPrimary, colors.onPrimary)
    } else {
        GoatPillColors(colors.foreground, colors.foregroundMuted, colors.focus)
    }
    val interaction = remember { MutableInteractionSource() }
    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .then(if (onClick == null) Modifier else Modifier.widthIn(min = GoatTokens.MinTouchTarget))
            .semantics(mergeDescendants = true) {
                accessibilityLabel?.let { contentDescription = it }
                this.selected = selected
            }
            .then(
                if (onClick == null) Modifier
                else Modifier.clickable(interaction, indication = null, enabled = enabled, role = role, onClick = onClick),
            ),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = CircleShape,
            color = if (selected) colors.primary else colors.card,
            border = if (selected) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .alpha(if (enabled) 1f else 0.5f)
                .clip(CircleShape)
                .indication(interaction, LocalIndication.current)
                .testTag(GOAT_PILL_TAG),
        ) {
            Row(
                modifier = Modifier
                    .heightIn(min = GoatPillSpec.MinHeight)
                    .padding(horizontal = GoatPillSpec.HorizontalPadding, vertical = GoatPillSpec.VerticalPadding),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(GoatPillSpec.Gap),
            ) { content(parts) }
        }
    }
}

private val pillTextStyle: TextStyle
    @Composable get() = readerTextStyle(
        MaterialTheme.typography.labelLarge.copy(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium),
    )

/** Icons and the widest label follow the reader's text size and the phone's font size. */
private val pillTextScale: Float
    @Composable get() = LocalGoatTextAppearance.current.textScale * LocalDensity.current.fontScale

@Composable
fun GoatPillLabel(text: String, color: Color, modifier: Modifier = Modifier, maxWidth: Dp = 160.dp) {
    Text(
        text = text,
        style = pillTextStyle,
        color = color,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier.widthIn(max = maxWidth * pillTextScale),
    )
}

/** Digits of one width, so a chip does not move while its count changes. */
@Composable
fun GoatPillCount(text: String, color: Color) {
    Text(text = text, style = pillTextStyle.copy(fontFeatureSettings = "tnum"), color = color, maxLines = 1)
}

@Composable
fun GoatPillIcon(icon: ImageVector, tint: Color) {
    Icon(imageVector = icon, contentDescription = null, tint = tint, modifier = Modifier.size(GoatPillSpec.IconSize * pillTextScale))
}
