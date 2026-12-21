package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.HourglassTop
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private const val CHATGPT_USAGE_URL = "https://chatgpt.com/#settings/Usage"
private const val CHATGPT_WORKSPACE_ADMIN_REQUEST =
    "Hi, I hit our workspace's ChatGPT usage limit for third-party apps. Could we increase the usage limit?"

/**
 * In-thread `UsageLimitRecoveryCard` (`B18-DTL-01` / `S2-13`, matching RN
 * `UsageLimitRecoveryCard.tsx` and `useGoat2UsageLimitRecovery.ts`): shows limit status, reset
 * timing, `"Retry now"` (`retry_thread`), `"Not now"` (`resolve_request { outcome: "cancel" }` or
 * local dismiss), optional ChatGPT plan/workspace guidance, and auto-resume / snooze controls.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ThreadUsageLimitRecoveryCard(
    recovery: ThreadUsageLimitRecoveryModel,
    canOperateThread: Boolean,
    responding: Boolean,
    onRetry: () -> Unit,
    onDismiss: () -> Unit,
    onToggleAutoResume: (() -> Unit)? = null,
    onToggleSnooze: (() -> Unit)? = null,
    errorMessage: String? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val uriHandler = LocalUriHandler.current
    var adminStatus by remember(recovery.requestId, recovery.runId) { mutableStateOf<String?>(null) }
    val enabled = canOperateThread && !responding

    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.HourglassTop,
                    contentDescription = null,
                    tint = colors.warning,
                    modifier = Modifier.size(15.dp),
                )
                Text(
                    text = if (recovery.isChatGptLimit) "ChatGPT usage limit reached" else "Usage limit reached",
                    style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
            }

            if (recovery.summary.isNotBlank()) {
                Text(
                    text = recovery.summary,
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
            }

            val resetCopy = when {
                recovery.resetUnknown -> "The provider did not say when this limit resets."
                !recovery.resetAt.isNullOrBlank() -> "Usage limit resets ${recovery.resetAt}."
                else -> "The provider did not report a reset time. Retry manually when your limit is available."
            }
            Text(
                text = resetCopy,
                style = PendingNoteStyle,
                color = colors.warning,
            )

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (!recovery.runId.isNullOrBlank()) {
                    GoatPrimaryButton(
                        text = if (responding) "Retrying…" else "Retry now",
                        enabled = enabled,
                        onClick = onRetry,
                    )
                }
                GoatPillButton(
                    text = "Not now",
                    enabled = enabled,
                    onClick = onDismiss,
                )
            }

            if (recovery.isChatGptLimit) {
                val guidance = when {
                    recovery.isWorkspaceLimit && adminStatus == "copied" ->
                        "Request copied. Send it to your workspace admin."
                    recovery.isWorkspaceLimit ->
                        "You've reached your workspace's limit for using your ChatGPT plan in other apps. Ask your workspace admin for increased usage limits."
                    else -> "Review your usage settings in ChatGPT."
                }
                Text(text = guidance, style = PendingNoteStyle, color = colors.foregroundMuted)
                GoatPillButton(
                    text = if (recovery.isWorkspaceLimit) "Copy request for admin" else "Manage usage",
                    enabled = !responding,
                    onClick = {
                        if (recovery.isWorkspaceLimit) {
                            clipboard.setText(AnnotatedString(CHATGPT_WORKSPACE_ADMIN_REQUEST))
                            adminStatus = "copied"
                        } else {
                            runCatching { uriHandler.openUri(CHATGPT_USAGE_URL) }
                                .onFailure { adminStatus = "open-failed" }
                        }
                    },
                )
                if (adminStatus == "open-failed") {
                    Text(
                        text = "Could not open ChatGPT. Go to chatgpt.com -> Settings -> Usage.",
                        style = PendingNoteStyle,
                        color = colors.danger,
                    )
                }
            }

            if (recovery.canSchedule && (onToggleAutoResume != null || onToggleSnooze != null)) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    onToggleAutoResume?.let { toggleResume ->
                        GoatPillButton(
                            text = if (recovery.autoResume) "Cancel auto-resume" else "Resume at reset",
                            enabled = enabled,
                            onClick = toggleResume,
                        )
                    }
                    onToggleSnooze?.let { toggleSnooze ->
                        GoatPillButton(
                            text = if (recovery.snoozed) "Wake now" else "Snooze until reset",
                            enabled = enabled,
                            onClick = toggleSnooze,
                        )
                    }
                }
            }

            if (!errorMessage.isNullOrBlank()) {
                Text(
                    text = errorMessage,
                    style = PendingNoteStyle,
                    color = colors.danger,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }
}
