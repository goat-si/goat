package si.goat.mobile.features.threads.detail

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
import androidx.compose.foundation.text.selection.SelectionContainer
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
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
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
    errorMessage: String? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val uriHandler = LocalUriHandler.current
    val clipboard = LocalClipboardManager.current
    val canRespond = request.responseCapability == RequestResponseCapability.LIVE
    val enabled = canOperateThread && canRespond && !isOffline && !responding
    val icon = when (request.targetKind) {
        ThreadHandoffTargetKind.BROWSER -> Icons.Outlined.OpenInBrowser
        ThreadHandoffTargetKind.DESKTOP -> Icons.Outlined.Devices
        ThreadHandoffTargetKind.PHONE -> Icons.Outlined.PhoneIphone
        ThreadHandoffTargetKind.OTHER -> Icons.Outlined.TouchApp
    }
    val metaLabel = when (request.targetKind) {
        ThreadHandoffTargetKind.DESKTOP -> "Desktop · ${if (request.opened) "Opened" else "Pending"}"
        ThreadHandoffTargetKind.BROWSER -> "Browser · ${if (request.opened) "Opened" else "Pending"}"
        ThreadHandoffTargetKind.PHONE -> "Phone · ${if (request.opened) "Opened" else "Pending"}"
        ThreadHandoffTargetKind.OTHER -> "Handoff · ${if (request.opened) "Opened" else "Pending"}"
    }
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
                Text(text = request.title, style = PendingTitleStyle, color = colors.foreground)
                if (request.reason.isNotBlank()) {
                    Text(text = request.reason, style = PendingBodyStyle, color = colors.foregroundMuted)
                }
            }

            if (isOffline) {
                Text(text = "Reconnect to answer.", style = PendingNoteStyle, color = colors.foregroundMuted)
            }

            if (!canRespond) {
                Text(
                    text = "This handoff can no longer be resumed from here.",
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
            }

            if (!request.opened && details == null) {
                val guidance = when (request.targetKind) {
                    ThreadHandoffTargetKind.DESKTOP ->
                        "Finish this step on the computer running GOAT, then confirm below."
                    ThreadHandoffTargetKind.BROWSER ->
                        "Finish this step in the agent's browser tab, then confirm below."
                    ThreadHandoffTargetKind.PHONE ->
                        "Finish authentication on the connected phone, then confirm below."
                    ThreadHandoffTargetKind.OTHER -> null
                }
                if (guidance != null) {
                    Text(text = guidance, style = PendingNoteStyle, color = colors.foregroundMuted)
                }
                GoatPrimaryButton(
                    text = if (responding) "Opening…" else "Review request",
                    enabled = enabled,
                    fullWidth = true,
                    onClick = onReview,
                )
            } else {
                details?.let { human ->
                    if (human.location.isNotBlank()) {
                        Text(text = human.location, style = PendingBodyStyle, color = colors.foreground)
                    }
                    human.fingerprint?.let { fp ->
                        Text(
                            text = "If your server provider shows a host key, check that it matches.",
                            style = PendingNoteStyle,
                            color = colors.foregroundMuted,
                        )
                        SelectionContainer {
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
                    human.url?.takeIf { ThreadRequestWireParser.isSafeExternalUrl(it) }?.let { safeUrl ->
                        GoatPrimaryButton(
                            text = "Open sign-in page",
                            enabled = enabled,
                            fullWidth = true,
                            onClick = { runCatching { uriHandler.openUri(safeUrl) } },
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
                            Column(modifier = Modifier.weight(1f)) {
                                Text("Verification code", style = PendingNoteStyle, color = colors.foregroundMuted)
                                Text(
                                    text = "•".repeat(code.length.coerceIn(6, 12)),
                                    style = PendingBodyStyle.copy(
                                        fontFamily = FontFamily.Monospace,
                                        fontWeight = FontWeight.SemiBold,
                                    ),
                                    color = colors.foreground,
                                    modifier = Modifier.semantics { contentDescription = "Verification code hidden" },
                                )
                            }
                            GoatPillButton(
                                text = "Copy",
                                icon = Icons.Outlined.ContentCopy,
                                enabled = enabled,
                                onClick = { clipboard.setText(AnnotatedString(code)) },
                            )
                        }
                    }
                    human.command?.let { cmd ->
                        Text(
                            text = "Run this in your own terminal on the computer that runs GOAT. If the server asks for a password, enter it there; GOAT never sees it.",
                            style = PendingNoteStyle,
                            color = colors.foregroundMuted,
                        )
                        SelectionContainer {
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
                    text = "Only you see these details. The agent never does.",
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
                val completeLabel = when {
                    request.isAppRequest -> "Allow for this conversation"
                    request.isSignIn -> "Approve"
                    else -> "I've completed this step"
                }
                GoatPrimaryButton(
                    text = if (responding) "Updating…" else completeLabel,
                    enabled = enabled,
                    fullWidth = true,
                    onClick = onComplete,
                )
                if (request.isAppRequest && request.apps.isNotEmpty() && onAllowAlways != null) {
                    GoatSecondaryButton(
                        text = "Always allow ${request.apps.joinToString(", ")}",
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
                        text = "Decline",
                        enabled = enabled,
                        onClick = onDecline,
                    )
                }
                if (request.canCancel) {
                    GoatPillButton(
                        text = "Cancel request",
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
                    text = "This connection cannot respond to handoffs.",
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}
