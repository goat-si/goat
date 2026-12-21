package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.util.Locale

/**
 * Pending cross-provider bot model switch deferred by the host while a turn is actively running
 * (`crates/goat2-host-core/src/core/actor/switch.rs`, `GoatBotDeferredSwitch.tsx`).
 */
data class GoatBotDeferredSwitchState(
    val targetModelId: String,
    val targetModelLabel: String,
    val targetProviderInstanceId: String,
    val targetProviderLabel: String,
    val runId: String,
) {
    val displayTarget: String
        get() = targetModelLabel.trim().ifEmpty { targetProviderLabel.trim().ifEmpty { targetModelId } }
}

/** EN / KO copy for the deferred bot model switch banner (`S1-P0-14`). */
object GoatBotDeferredSwitchCopy {
    fun isKorean(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.equals("ko", ignoreCase = true)

    fun notice(targetLabel: String, locale: Locale = Locale.getDefault()): String {
        val clean = targetLabel.trim()
        return if (isKorean(locale)) {
            if (clean.isNotEmpty()) "$clean · 다음 턴에 적용" else "다음 턴에 적용"
        } else {
            if (clean.isNotEmpty()) "$clean · Applies next turn" else "Applies next turn"
        }
    }

    fun switchNowLabel(locale: Locale = Locale.getDefault()): String =
        if (isKorean(locale)) "지금 전환" else "Switch now"

    fun switchNowA11y(targetLabel: String, locale: Locale = Locale.getDefault()): String {
        val clean = targetLabel.trim().ifEmpty { if (isKorean(locale)) "새 모델" else "new model" }
        return if (isKorean(locale)) {
            "현재 턴을 중단하고 지금 $clean(으)로 전환"
        } else {
            "Stop the current turn and switch to $clean now"
        }
    }

    fun inlineSummary(targetLabel: String, locale: Locale = Locale.getDefault()): String =
        "${notice(targetLabel, locale)} · ${switchNowLabel(locale)}"
}

/**
 * Compact Recessed Precision banner docked above [GoatBotComposerBar] while a cross-provider
 * model switch waits for the running turn to finish (`S1-P0-14`, RN `GoatBotDeferredSwitch.tsx`).
 * Shares `isStoppingRun` with the composer Stop button so tapping both never dispatches duplicate interrupts.
 */
@Composable
internal fun GoatBotDeferredSwitchBanner(
    deferred: GoatBotDeferredSwitchState,
    mayStop: Boolean,
    stopping: Boolean,
    onSwitchNow: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val config = LocalConfiguration.current
    val locale = if (config.locales.size() > 0) config.locales[0] else Locale.getDefault()
    val noticeText = GoatBotDeferredSwitchCopy.notice(deferred.displayTarget, locale)
    val switchNowText = GoatBotDeferredSwitchCopy.switchNowLabel(locale)
    val switchNowA11y = GoatBotDeferredSwitchCopy.switchNowA11y(deferred.displayTarget, locale)

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = GoatLayout.ComposerScreenInset, vertical = 2.dp)
            .testTag("goat-bot-deferred-switch")
            .semantics { liveRegion = LiveRegionMode.Polite },
        shape = RoundedCornerShape(10.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .padding(horizontal = 12.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = noticeText,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f, fill = false)
                    .padding(vertical = 8.dp),
            )
            if (mayStop) {
                Text(
                    text = "·",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                Box(
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .alpha(if (stopping) 0.5f else 1f)
                        .testTag("goat-bot-deferred-switch-now")
                        .clickable(
                            enabled = !stopping,
                            role = Role.Button,
                            onClick = onSwitchNow,
                        )
                        .semantics { contentDescription = switchNowA11y }
                        .padding(horizontal = 4.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = switchNowText,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.foreground,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}
