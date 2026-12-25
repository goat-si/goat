package si.goat.mobile.features.threads.detail

import android.text.format.DateUtils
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** The host's reset time as a day and a clock time of the person who reads it. */
@Composable
private fun limitResetTime(resetAt: String): String {
    val context = LocalContext.current
    val at = LiveGoatCoreClientProjections.parseRfc3339Ms(resetAt) ?: return resetAt
    return DateUtils.formatDateTime(context, at, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_ALL)
}

private const val CHATGPT_USAGE_URL = "https://chatgpt.com/#settings/Usage"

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
                    text = stringResource(if (recovery.isChatGptLimit) R.string.b33_limit_chatgpt else R.string.b33_limit),
                    style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
            }

            // The line about the reset below says the same.
            if (recovery.summary.isNotBlank() && !(recovery.resetUnknown && recovery.summary == USAGE_LIMIT_RESET_UNSAID)) {
                Text(
                    text = if (recovery.summary == USAGE_LIMIT_SUMMARY) stringResource(R.string.b33_limit_sentence) else recovery.summary,
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
            }

            val resetCopy = when {
                recovery.resetUnknown -> stringResource(R.string.b33_limit_unsaid)
                !recovery.resetAt.isNullOrBlank() -> stringResource(R.string.b33_limit_resets, limitResetTime(recovery.resetAt))
                else -> stringResource(R.string.b33_limit_unreported)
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
                        text = stringResource(if (responding) R.string.common_retrying else R.string.b33_retry_now),
                        enabled = enabled,
                        onClick = onRetry,
                    )
                }
                GoatPillButton(
                    text = stringResource(R.string.b22_voice_not_now),
                    enabled = enabled,
                    onClick = onDismiss,
                )
            }

            if (recovery.isChatGptLimit) {
                val guidance = when {
                    recovery.isWorkspaceLimit && adminStatus == "copied" ->
                        stringResource(R.string.b33_limit_copied)
                    recovery.isWorkspaceLimit ->
                        stringResource(R.string.b33_limit_workspace)
                    else -> stringResource(R.string.b33_limit_review)
                }
                Text(text = guidance, style = PendingNoteStyle, color = colors.foregroundMuted)
                val adminRequest = stringResource(R.string.b33_limit_request)
                GoatPillButton(
                    text = stringResource(if (recovery.isWorkspaceLimit) R.string.b33_limit_copy else R.string.usage_limits_manage_usage),
                    enabled = !responding,
                    onClick = {
                        if (recovery.isWorkspaceLimit) {
                            clipboard.setText(AnnotatedString(adminRequest))
                            adminStatus = "copied"
                        } else {
                            runCatching { uriHandler.openUri(CHATGPT_USAGE_URL) }
                                .onFailure { adminStatus = "open-failed" }
                        }
                    },
                )
                if (adminStatus == "open-failed") {
                    Text(
                        text = stringResource(R.string.b33_limit_open_failed),
                        style = PendingNoteStyle,
                        color = colors.danger,
                    )
                }
            }

            if (recovery.canSchedule && onToggleSnooze != null) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    onToggleSnooze?.let { toggleSnooze ->
                        GoatPillButton(
                            text = stringResource(if (recovery.snoozed) R.string.b33_wake_now else R.string.b33_snooze_until_reset),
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
