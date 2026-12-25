package si.goat.mobile.features.pairing.flow

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.outlined.Cloud
import androidx.compose.material.icons.outlined.DesktopMac
import androidx.compose.material.icons.outlined.DesktopWindows
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.LaptopMac
import androidx.compose.material.icons.outlined.Memory
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.pairing.pairing.ConnectionDiagnosis
import si.goat.mobile.features.pairing.pairing.ConnectionHopResult
import si.goat.mobile.features.pairing.pairing.EnvironmentMachineKind
import si.goat.mobile.designsystem.theme.GoatTheme
import java.util.Locale
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.designsystem.l10n.appCopy

private fun hopMark(result: ConnectionHopResult): String = when (result) {
    ConnectionHopResult.OK -> "✓"
    ConnectionHopResult.FAILED -> "✕"
    ConnectionHopResult.UNCHECKED -> "–"
}

private fun hopNote(result: ConnectionHopResult, help: CopyTranslator): String = when (result) {
    ConnectionHopResult.OK -> ""
    ConnectionHopResult.FAILED -> " · " + help("Failed")
    ConnectionHopResult.UNCHECKED -> " · " + help("Not checked")
}

/**
 * The words of a machine's connection: its status line, and what failed and what to try (LivePairingHost.diagnoseHostConnection). They are
 * written in English there and shown in the phone's language here. "Copy diagnostics" stays in English for the person who helps.
 */
@Composable
internal fun connectionHelpCopy(): CopyTranslator {
    val context = LocalContext.current
    val configuration = LocalConfiguration.current
    return remember(context, configuration) {
        CopyTranslator(
            context.resources.getStringArray(R.array.b33_connection_source).asList(),
            context.resources.getStringArray(R.array.b33_connection_text).asList(),
        )
    }
}

/**
 * Copies [text] via Android [ClipboardManager] and emits tactile feedback, matching RN
 * `copyTextWithHaptic` (`apps/mobile/src/lib/copyTextWithHaptic.ts`).
 */
private fun copyTextToClipboardWithHaptic(
    context: Context,
    hapticFeedback: HapticFeedback,
    label: String,
    text: String,
) {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
    if (clipboard != null) {
        runCatching {
            clipboard.setPrimaryClip(ClipData.newPlainText(label, text))
        }
    }
    runCatching {
        hapticFeedback.performHapticFeedback(HapticFeedbackType.LongPress)
    }
}

private tailrec fun Context.isActivityContext(): Boolean = when (this) {
    is Activity -> true
    is ContextWrapper -> baseContext.isActivityContext()
    else -> false
}

/** Fail-closed external HTTP(S) allowlist matching RN `isAllowedExternalUrl`. */
private fun isAllowedExternalUrl(raw: String): Boolean {
    if (raw.isEmpty() || raw.trim() != raw) return false
    if (raw.any { ch -> ch.code <= 0x1f || ch.code == 0x7f }) return false
    val uri = runCatching { Uri.parse(raw) }.getOrNull() ?: return false
    val scheme = uri.scheme?.lowercase(Locale.ROOT) ?: return false
    if (scheme != "https" && scheme != "http") return false
    if (!raw.startsWith("https://", ignoreCase = true) && !raw.startsWith("http://", ignoreCase = true)) {
        return false
    }
    if (uri.host.isNullOrEmpty()) return false
    if (!uri.userInfo.isNullOrEmpty()) return false
    return true
}

private fun openExternalUrl(context: Context, url: String) {
    if (!isAllowedExternalUrl(url)) return
    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
        if (!context.isActivityContext()) {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
    }
    runCatching { context.startActivity(intent) }
}

/**
 * Port of RN `ConnectionDiagnosisDetails` (`features/connection/ConnectionDiagnosisDetails.tsx`,
 * Android branch: no iOS Local Network Settings button).
 */
@Composable
fun ConnectionDiagnosisDetails(
    hostLabel: String,
    diagnosis: ConnectionDiagnosis,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val help = connectionHelpCopy()
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val hapticFeedback = LocalHapticFeedback.current
    val moreInfoUrl = diagnosis.moreInfoUrl?.takeIf { it.isNotBlank() }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            diagnosis.hops.forEach { hop ->
                Text(
                    text = "${hopMark(hop.result)}  ${help(hop.label)}${hopNote(hop.result, help)}",
                    style = PairingText.sm,
                    color = if (hop.result == ConnectionHopResult.FAILED) {
                        colors.danger
                    } else {
                        colors.foregroundMuted
                    },
                )
            }
        }

        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = tr("What to try"),
                style = PairingText.sm.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
            )
            diagnosis.steps.forEachIndexed { index, step ->
                Text(
                    text = "${index + 1}. ${help(step)}",
                    style = PairingText.sm,
                    color = colors.foregroundMuted,
                )
            }
        }

        if (diagnosis.facts.isNotEmpty()) {
            val factsText = remember(diagnosis.facts, help) {
                diagnosis.facts.joinToString(separator = "\n") { (label, value) ->
                    // The other values are codes, numbers and times.
                    "${help(label)}: ${if (label == "Route") help(value) else value}"
                }
            }
            SelectionContainer {
                Text(
                    text = factsText,
                    style = PairingText.xs.copy(fontFamily = FontFamily.Monospace),
                    color = colors.foregroundMuted,
                )
            }
        }

        PairingPill(
            label = tr("Copy diagnostics"),
            icon = Icons.Rounded.ContentCopy,
            tone = PairingPillTone.Secondary,
            onClick = {
                copyTextToClipboardWithHaptic(
                    context = context,
                    hapticFeedback = hapticFeedback,
                    label = tr("$hostLabel connection diagnostics"),
                    text = diagnosis.copyText,
                )
            },
        )

        if (moreInfoUrl != null) {
            PairingPill(
                label = tr("More info"),
                icon = Icons.AutoMirrored.Rounded.OpenInNew,
                tone = PairingPillTone.Secondary,
                onClick = { openExternalUrl(context, moreInfoUrl) },
            )
        }
    }
}

/** Maps RN `EnvironmentMachineKind` (`components/EnvironmentMachineSymbol.tsx`) to Material icons. */
internal fun machineKindIcon(kind: EnvironmentMachineKind): ImageVector = when (kind) {
    EnvironmentMachineKind.SERVER -> Icons.Outlined.Dns
    EnvironmentMachineKind.CLOUD -> Icons.Outlined.Cloud
    EnvironmentMachineKind.LINUX -> Icons.Outlined.Terminal
    EnvironmentMachineKind.DESKTOP -> Icons.Outlined.DesktopWindows
    EnvironmentMachineKind.LAPTOP -> Icons.Outlined.LaptopMac
    EnvironmentMachineKind.MAC_MINI -> Icons.Outlined.Memory
    EnvironmentMachineKind.MAC_STUDIO -> Icons.Outlined.DesktopMac
}

/**
 * Status line with optional underlined trace ID that copies on long-press, porting RN
 * `ConnectionTraceId` (`features/connection/ConnectionTraceId.tsx`).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun EnvironmentStatusLine(
    statusLabel: String,
    traceId: String?,
    isFailure: Boolean,
    expanded: Boolean,
    onToggle: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val statusColor = if (isFailure) colors.danger else colors.foregroundMuted
    val maxLines = if (expanded) Int.MAX_VALUE else 1
    if (traceId != null) {
        val context = LocalContext.current
        val hapticFeedback = LocalHapticFeedback.current
        val copyTraceId = {
            copyTextToClipboardWithHaptic(
                context = context,
                hapticFeedback = hapticFeedback,
                label = "connection-trace-id",
                text = traceId,
            )
        }
        val traceIdLabel = tr("Trace ID:")
        val annotated = remember(statusLabel, traceId, traceIdLabel) {
            buildAnnotatedString {
                append(statusLabel)
                append(" $traceIdLabel ")
                withStyle(SpanStyle(textDecoration = TextDecoration.Underline)) {
                    append(traceId)
                }
            }
        }
        Text(
            text = annotated,
            style = PairingText.xs,
            color = statusColor,
            maxLines = maxLines,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .semantics {
                    contentDescription =
                        tr("$statusLabel. Copy trace ID $traceId. Long press to copy the trace ID")
                    customActions = listOf(
                        CustomAccessibilityAction(label = tr("Copy trace ID")) {
                            copyTraceId()
                            true
                        },
                    )
                }
                .combinedClickable(
                    onClick = onToggle,
                    onLongClick = copyTraceId,
                    onLongClickLabel = tr("Copy trace ID"),
                ),
        )
    } else {
        Text(
            text = statusLabel,
            style = PairingText.xs,
            color = statusColor,
            maxLines = maxLines,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
