package si.goat.mobile.features.threads.detail

import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.features.richcontent.RichContentWebLinks
import androidx.compose.foundation.background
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
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.OpenInBrowser
import androidx.compose.material.icons.outlined.PhoneIphone
import androidx.compose.material.icons.outlined.TouchApp
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.RequestResponseCapability

/**
 * In-thread `HumanHandoffCard` (`B18-DTL-01` / `S2-13`, matching RN `HumanHandoffCard.tsx` and
 * iOS Build 17): two-step `"Review request"` (`handoff_take_over`) revealing private human-only
 * instructions (`location`, `fingerprint`, safe `https://` sign-in URL, verification code, terminal
 * command), followed by `"I've completed this step"` (`resolve_request { outcome: "accept" }`),
 * `"Decline"` (where allowed), and `"Cancel request"` (`resolve_request { outcome: "cancel" }`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ThreadHumanHandoffCard(
    request: ThreadPendingHandoffRequest,
    canOperateThread: Boolean,
    isOffline: Boolean,
    responding: Boolean,
    onReview: () -> Unit,
    onComplete: () -> Unit,
    onDecline: () -> Unit,
    onCancel: () -> Unit,
    onAllowAlways: (() -> Unit)? = null,
    /** Opens the agent's browser tab for the step. */
    onSolve: (() -> Unit)? = null,
    errorMessage: String? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val uriHandler = LocalUriHandler.current
    val context = LocalContext.current
    val clipboard = rememberBoundedClipboard()
    val canRespond = request.responseCapability == RequestResponseCapability.LIVE
    val enabled = canOperateThread && canRespond && !isOffline && !responding
    val icon = when (request.targetKind) {
        ThreadHandoffTargetKind.BROWSER -> Icons.Outlined.OpenInBrowser
        ThreadHandoffTargetKind.DESKTOP -> Icons.Outlined.Devices
        ThreadHandoffTargetKind.PHONE -> Icons.Outlined.PhoneIphone
        ThreadHandoffTargetKind.OTHER -> Icons.Outlined.TouchApp
    }
    val tr = appCopy()
    val target = stringResource(
        when (request.targetKind) {
            ThreadHandoffTargetKind.DESKTOP -> R.string.w11f_remote_desktop
            ThreadHandoffTargetKind.BROWSER -> R.string.w11f_remote_browser
            ThreadHandoffTargetKind.PHONE -> R.string.b33_phone
            ThreadHandoffTargetKind.OTHER -> R.string.inbox_queue_handoff
        },
    )
    val need = when (request.need) {
        "captcha" -> R.string.w4c_need_captcha
        "auth_wall", "oauth" -> R.string.w4c_need_sign_in
        "two_factor" -> R.string.w4c_need_two_factor
        "payment" -> R.string.w4c_need_payment
        else -> null
    }
    val metaLabel = (need?.let { stringResource(it) } ?: target) + " · " +
        stringResource(if (request.opened) R.string.b33_handoff_opened else R.string.b23_acct_pending)
    val details = request.humanDetails ?: if (request.opened && !request.location.isNullOrBlank()) {
        ThreadHandoffHumanDetails(location = request.location)
    } else {
        null
    }

    GoatCard(radius = PendingCardRadius, modifier = modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(icon, null, tint = colors.warning, modifier = Modifier.size(14.dp))
                    Text(
                        text = metaLabel,
                        style = PendingBadgeStyle,
                        color = colors.warning,
                        modifier = Modifier.semantics { heading() },
                    )
                }
                Text(text = handoffTitle(request.title), style = PendingTitleStyle, color = colors.foreground)
                if (request.reason.isNotBlank()) {
                    Text(text = request.reason, style = PendingBodyStyle, color = colors.foregroundMuted)
                }
            }

            if (isOffline) {
                Text(text = stringResource(R.string.inbox_handoff_reconnect), style = PendingNoteStyle, color = colors.foregroundMuted)
            }

            if (!canRespond) {
                Text(
                    text = stringResource(R.string.b33_handoff_gone),
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
            }

            if (!request.opened && details == null) {
                val guidance = when (request.targetKind) {
                    ThreadHandoffTargetKind.DESKTOP -> R.string.inbox_handoff_desktop
                    ThreadHandoffTargetKind.BROWSER -> R.string.inbox_handoff_browser
                    ThreadHandoffTargetKind.PHONE -> R.string.b33_handoff_phone
                    ThreadHandoffTargetKind.OTHER -> null
                }
                if (guidance != null) {
                    Text(text = stringResource(guidance), style = PendingNoteStyle, color = colors.foregroundMuted)
                }
                GoatPrimaryButton(
                    text = stringResource(if (responding) R.string.b33_opening else if (onSolve != null) R.string.w4c_handoff_solve else R.string.inbox_handoff_review),
                    enabled = enabled,
                    fullWidth = true,
                    onClick = onSolve ?: onReview,
                )
            } else {
                details?.let { human ->
                    if (human.location.isNotBlank()) {
                        Text(text = tr.phrase(human.location), style = PendingBodyStyle, color = colors.foreground)
                    }
                    human.fingerprint?.let { fp ->
                        Text(
                            text = tr("If your server provider shows a host key, check that it matches."),
                            style = PendingNoteStyle,
                            color = colors.foregroundMuted,
                        )
                        GoatSelectionContainer {
                            Text(
                                text = fp,
                                style = PendingNoteStyle.copy(fontFamily = FontFamily.Monospace),
                                color = colors.foreground,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(colors.groupedCard, RoundedCornerShape(10.dp))
                                    .padding(10.dp),
                            )
                        }
                    }
                    human.url?.takeIf { ThreadRequestWireParser.isSafeHttpsUrl(it) }?.let { safeUrl ->
                        GoatPrimaryButton(
                            text = tr("Open sign-in page"),
                            enabled = enabled,
                            fullWidth = true,
                            onClick = { RichContentWebLinks.openBrowserOrSay(context, uriHandler, safeUrl) },
                        )
                    }
                    human.userCode?.let { code ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(colors.groupedCard, RoundedCornerShape(10.dp))
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            val codeHidden = stringResource(R.string.b33_code_hidden)
                            Column(modifier = Modifier.weight(1f)) {
                                Text(tr("Verification code"), style = PendingNoteStyle, color = colors.foregroundMuted)
                                Text(
                                    text = "•".repeat(code.length.coerceIn(6, 12)),
                                    style = PendingBodyStyle.copy(
                                        fontFamily = FontFamily.Monospace,
                                        fontWeight = FontWeight.SemiBold,
                                    ),
                                    color = colors.foreground,
                                    modifier = Modifier.semantics { contentDescription = codeHidden },
                                )
                            }
                            GoatPillButton(
                                text = stringResource(R.string.action_copy),
                                icon = Icons.Outlined.ContentCopy,
                                enabled = enabled,
                                onClick = { clipboard.copy(code) },
                            )
                        }
                    }
                    human.command?.let { cmd ->
                        Text(
                            text = tr("Run this in your own terminal on the computer that runs GOAT. If the server asks for a password, enter it there; GOAT never sees it."),
                            style = PendingNoteStyle,
                            color = colors.foregroundMuted,
                        )
                        GoatSelectionContainer {
                            Text(
                                text = cmd,
                                style = PendingNoteStyle.copy(fontFamily = FontFamily.Monospace),
                                color = colors.foreground,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(colors.groupedCard, RoundedCornerShape(10.dp))
                                    .padding(10.dp),
                            )
                        }
                    }
                }
                Text(
                    text = tr("Only you see these details. The agent never does."),
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
                val completeLabel = when {
                    request.isAppRequest -> stringResource(R.string.inbox_handoff_session)
                    request.isSignIn -> stringResource(R.string.inbox_approve)
                    else -> stringResource(R.string.inbox_handoff_completed)
                }
                if (onSolve != null) {
                    GoatSecondaryButton(text = stringResource(R.string.w4c_handoff_solve), enabled = enabled, fullWidth = true, onClick = onSolve)
                }
                GoatPrimaryButton(
                    text = if (responding) tr("Updating…") else completeLabel,
                    enabled = enabled,
                    fullWidth = true,
                    onClick = onComplete,
                )
                if (request.isAppRequest && request.apps.isNotEmpty() && onAllowAlways != null) {
                    GoatSecondaryButton(
                        text = stringResource(R.string.inbox_handoff_always, request.apps.joinToString(", ")),
                        enabled = enabled,
                        fullWidth = true,
                        onClick = onAllowAlways,
                    )
                }
            }

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (request.allowsDecline) {
                    GoatPillButton(
                        text = stringResource(R.string.inbox_queue_decline),
                        enabled = enabled,
                        onClick = onDecline,
                    )
                }
                if (request.canCancel) {
                    GoatPillButton(
                        text = stringResource(R.string.inbox_handoff_cancel),
                        enabled = enabled,
                        onClick = onCancel,
                    )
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
            if (!canOperateThread) {
                Text(
                    text = stringResource(R.string.b33_handoff_cannot),
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

/** The title a request without one gets from [ThreadRequestWireParser], in the phone's language. Any other title is the agent's own. */
@Composable
private fun handoffTitle(title: String): String = when (title) {
    "Finish a step" -> stringResource(R.string.b33_handoff_step)
    "Handoff requested" -> stringResource(R.string.b33_handoff_requested)
    "Sign in required" -> stringResource(R.string.b33_sign_in_required)
    else -> title
}
