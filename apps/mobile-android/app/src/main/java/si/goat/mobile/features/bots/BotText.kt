package si.goat.mobile.features.bots

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton

/** Picks the Korean or English copy of a bot view, as the views under bots/work do. */
internal class BotText(val korean: Boolean) {
    fun of(english: String, korean: String): String = if (this.korean) korean else english
}

@Composable
internal fun rememberBotText(): BotText {
    val locales = LocalConfiguration.current.locales
    val locale = if (locales.isEmpty) Locale.getDefault() else locales[0] ?: Locale.getDefault()
    val korean = GoatTokens.isKoreanLocale(locale) || GoatTokens.isKoreanLocale(Locale.getDefault())
    return remember(korean) { BotText(korean) }
}

/** The bot Home card: hairline rim, no shadow. */
@Composable
internal fun BotCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp), content = content)
    }
}

@Composable
internal fun BotSectionTitle(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.titleMedium,
        color = GoatTheme.colors.foreground,
        modifier = Modifier.semantics { heading() },
    )
}

/** A pill action with a full touch target. For a screen reader, [about] names what it acts on and [spoken] replaces the label. */
@Composable
internal fun BotPill(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    about: String? = null,
    spoken: String? = null,
    primary: Boolean = false,
    enabled: Boolean = true,
) {
    AutomationPillButton(
        label = label,
        onClick = onClick,
        modifier = modifier.heightIn(min = GoatTokens.MinTouchTarget),
        primary = primary,
        enabled = enabled,
        accessibilityLabel = spoken ?: if (about.isNullOrBlank()) label else "$label, $about",
    )
}
