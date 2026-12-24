package si.goat.mobile.features.inbox

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.components.GoatInboxError
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import java.net.URI
import si.goat.mobile.features.bots.RoutedMarkdown
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * `S3-05` Two-Step Human Handoff Completion (`HumanHandoffCard.tsx:266-428` & iOS
 * `InboxHandoffBodyView.swift` parity):
 * Step 1: `Review request` -> `handoff_take_over` -> returns [InboxHandoffHuman].
 * Step 2: Shows `location`, optional `fingerprint`, strictly validated `http`/`https` sign-in URL,
 * masked `userCode` with reveal toggle & expiring sensitive clipboard copy, optional `command`,
 * and primary completion action -> `resolve_request` (`outcome: "accept"`).
 */
fun validatedHandoffSignInUrl(raw: String): String? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty() || trimmed.any { it.isISOControl() || it.isWhitespace() }) return null
    val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
    val scheme = uri.scheme?.lowercase() ?: return null
    if (scheme != "http" && scheme != "https") return null
    val host = uri.host?.trim().orEmpty()
    if (host.isEmpty() || isWebLinkNeverFromAMessage(trimmed)) return null
    return trimmed
}

/** Masks every alphanumeric/non-separator character so plaintext verification codes are hidden by default. */
fun maskHandoffUserCode(code: String): String {
    val trimmed = code.trim()
    if (trimmed.isEmpty()) return ""
    return buildString(trimmed.length) {
        for (ch in trimmed) {
            append(if (ch == '-' || ch == ' ') ch else '\u2022')
        }
    }
}

/**
 * Copies sensitive handoff values (`userCode`, `command`) to Android's clipboard flagged as
 * `EXTRA_IS_SENSITIVE = true` (API 33+) and clears the clipboard automatically after [ttlMs] on a
 * lifecycle-surviving scope (so switching to a browser or collapsing a row never leaves plaintext
 * on the clipboard), plus supports immediate [clearNow] on handoff resolution/close.
 */
class HandoffExpiringClipboard(
    context: Context,
    private val scope: CoroutineScope = sharedExpiryScope,
    private val ttlMs: Long = DEFAULT_TTL_MS,
) {
    private val appContext: Context = context.applicationContext ?: context
    private val lock = Any()
    private var clearJob: Job? = null
    private var lastCopiedValue: String? = null

    fun copySensitive(
        label: String,
        value: String,
        onExpired: (() -> Unit)? = null,
    ): Boolean {
        val clipboard = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return false
        val clip = ClipData.newPlainText(label, value)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val extras = PersistableBundle().apply {
                putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
            }
            clip.description.extras = extras
        }
        clipboard.setPrimaryClip(clip)
        synchronized(lock) {
            lastCopiedValue = value
            clearJob?.cancel()
            clearJob = scope.launch {
                delay(ttlMs)
                clearIfMatches(value)
                onExpired?.invoke()
            }
        }
        return true
    }

    fun clearNow() {
        val valueToClear = synchronized(lock) {
            clearJob?.cancel()
            clearJob = null
            val v = lastCopiedValue
            lastCopiedValue = null
            v
        }
        if (valueToClear != null) {
            clearIfMatches(valueToClear)
        }
    }

    fun clearIfMatches(expectedValue: String) {
        val clipboard = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        val currentText = runCatching {
            clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()
        }.getOrNull()
        if (currentText == expectedValue) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                runCatching { clipboard.clearPrimaryClip() }
                    .onFailure { clipboard.setPrimaryClip(ClipData.newPlainText("", "")) }
            } else {
                clipboard.setPrimaryClip(ClipData.newPlainText("", ""))
            }
        }
        synchronized(lock) {
            if (lastCopiedValue == expectedValue) {
                lastCopiedValue = null
            }
        }
    }

    companion object {
        const val DEFAULT_TTL_MS: Long = 60_000L
        private val sharedExpiryScope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
}

internal fun parseHandoffHumanFromJson(
    raw: String,
    fallbackLocation: String? = null,
): InboxHandoffHuman {
    val root = runCatching { JSONObject(raw) }.getOrNull()
    val takeOver = root?.optJSONObject("handoffTakeOver") ?: root?.optJSONObject("handoff_take_over")
    val humanObj = takeOver?.optJSONObject("human")
        ?: root?.optJSONObject("human")
        ?: takeOver
        ?: root

    fun pick(vararg keys: String): String? = keys.firstNotNullOfOrNull { key ->
        if (humanObj == null || humanObj.isNull(key)) null
        else humanObj.optString(key).trim().ifEmpty { null }
    }

    val targetLabel = takeOver?.optJSONObject("target")?.let { target ->
        val kind = target.optString("kind").trim().lowercase()
        when (kind) {
            "browser", "browser_tab" -> "The agent's browser tab"
            "desktop" -> "The computer running GOAT"
            "phone", "device" -> "The connected device"
            else -> null
        }
    }

    val location = pick("location")
        ?: fallbackLocation?.trim()?.ifEmpty { null }
        ?: targetLabel
        ?: InboxHandoffHuman.DEFAULT_LOCATION

    return InboxHandoffHuman(
        location = location,
        fingerprint = pick("fingerprint"),
        url = pick("url"),
        userCode = pick("userCode", "user_code"),
        command = pick("command"),
        expiresAt = pick("expiresAt", "expires_at"),
    )
}

@Composable
internal fun InboxHandoffBody(
    item: InboxQueueItem,
    enabled: Boolean,
    busy: Boolean,
    openedHuman: InboxHandoffHuman?,
    actions: InboxQueueViewModel,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current
    // Hosted on actions/app-lifetime scope so leaving to a browser never cancels the 60s expiry timer.
    val expiringClipboard = remember(actions, context) { actions.clipboardFor(context) }
    var userCodeRevealed by remember(item.id, item.requestId) { mutableStateOf(false) }
    var copiedField by remember(item.id, item.requestId) { mutableStateOf<String?>(null) }
    var urlError by remember(item.id, item.requestId) { mutableStateOf<String?>(null) }

    Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
    item.detail?.let { RoutedMarkdown(it, item.environmentId, threadId = item.threadId) }
    if (item.handoffStateLabel != null) {
        val meta = if (item.desktopHandoff) {
            stringResource(R.string.inbox_queue_desktop_state, item.handoffStateLabel)
        } else {
            "${item.handoffKindLabel ?: stringResource(R.string.inbox_queue_handoff)} \u00b7 ${item.handoffStateLabel}"
        }
        Text(meta, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
    if (item.paused) Text(stringResource(R.string.inbox_handoff_reconnect), color = colors.foregroundMuted)

    val effectiveOpened = item.handoffOpened || openedHuman != null
    val human = openedHuman ?: item.handoffHuman ?: if (effectiveOpened) {
        InboxHandoffHuman(location = item.handoffLocation ?: InboxHandoffHuman.DEFAULT_LOCATION)
    } else null

    if (effectiveOpened && human != null && item.canOperate && !item.paused) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.secondarySurface, RoundedCornerShape(GoatRadius.InsetSection))
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(tr.phrase(human.location), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)

            human.fingerprint?.let { fingerprint ->
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        tr("If your server provider shows a host key, check that it matches."),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    SelectionContainer {
                        Text(
                            fingerprint,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foreground,
                        )
                    }
                }
            }

            human.url?.let { rawUrl ->
                GoatInboxActionPill(
                    label = tr("Open sign-in page"),
                    primary = true,
                    enabled = enabled,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    val safeUrl = validatedHandoffSignInUrl(rawUrl)
                    if (safeUrl == null) {
                        urlError = tr("Could not open the sign-in page.")
                    } else {
                        urlError = null
                        runCatching { uriHandler.openUri(safeUrl) }
                            .onFailure { urlError = tr("Could not open the sign-in page.") }
                    }
                }
            }

            human.userCode?.let { userCode ->
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.screen, RoundedCornerShape(12.dp))
                        .padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(tr("Verification code"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                    Text(
                        text = if (userCodeRevealed) userCode else maskHandoffUserCode(userCode),
                        style = MaterialTheme.typography.titleMedium.copy(fontFamily = FontFamily.Monospace),
                        color = colors.foreground,
                    )
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(onClick = { userCodeRevealed = !userCodeRevealed }, enabled = enabled) {
                            Text(if (userCodeRevealed) tr("Hide") else tr("Reveal"), color = colors.foreground)
                        }
                        TextButton(
                            onClick = {
                                if (expiringClipboard.copySensitive("Verification code", userCode) {
                                        if (copiedField == "userCode") copiedField = null
                                    }
                                ) {
                                    copiedField = "userCode"
                                }
                            },
                            enabled = enabled,
                        ) {
                            Text(
                                if (copiedField == "userCode") tr("Copied \u00b7 clears in 60s") else tr("Copy"),
                                color = colors.foreground,
                            )
                        }
                    }
                }
            }

            human.command?.let { command ->
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        tr("Run this in your own terminal on the computer that runs GOAT. If the server asks for a password, enter it there; GOAT never sees it."),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    SelectionContainer {
                        Text(
                            command,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foreground,
                        )
                    }
                    TextButton(
                        onClick = {
                            if (expiringClipboard.copySensitive("Command", command) {
                                    if (copiedField == "command") copiedField = null
                                }
                            ) {
                                copiedField = "command"
                            }
                        },
                        enabled = enabled,
                    ) {
                        Text(
                            if (copiedField == "command") tr("Copied \u00b7 clears in 60s") else tr("Copy command"),
                            color = colors.foreground,
                        )
                    }
                }
            }

            Text(
                tr("Only you see these details. The agent never does."),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
    } else if (!effectiveOpened && (item.desktopHandoff || item.handoffKind == InboxHandoffKind.BROWSER)) {
        Text(
            stringResource(if (item.desktopHandoff) R.string.inbox_handoff_desktop else R.string.inbox_handoff_browser),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }

    urlError?.let { GoatInboxError(tr.phrase(it)) }

    val effectiveItem = if (effectiveOpened && !item.handoffOpened) item.copy(handoffOpened = true, handoffHuman = human) else item
    InboxHandoffAction.entries.filter(effectiveItem::showsHandoff).forEach { action ->
        val label = when (action) {
            InboxHandoffAction.OPENED -> if (busy) stringResource(R.string.inbox_queue_waiting_update) else stringResource(R.string.inbox_handoff_review)
            InboxHandoffAction.COMPLETED -> if (busy) stringResource(R.string.inbox_queue_waiting_update) else stringResource(
                when (effectiveItem.handoffKind) {
                    InboxHandoffKind.SSH_KEY -> R.string.inbox_handoff_key
                    InboxHandoffKind.UPDATE -> R.string.inbox_handoff_update
                    InboxHandoffKind.APPROVAL, InboxHandoffKind.TRUST_HOST -> R.string.inbox_approve
                    else -> R.string.inbox_handoff_completed
                },
            )
            InboxHandoffAction.ALLOW_SESSION -> stringResource(R.string.inbox_handoff_session)
            InboxHandoffAction.ALLOW_ALWAYS -> stringResource(R.string.inbox_handoff_always, effectiveItem.handoffApps.joinToString(", "))
            InboxHandoffAction.DECLINED -> stringResource(R.string.inbox_queue_decline)
            InboxHandoffAction.CANCELLED -> stringResource(
                if (effectiveItem.handoffKind == InboxHandoffKind.UPDATE) R.string.inbox_handoff_cancel_update else R.string.inbox_handoff_cancel,
            )
        }
        GoatInboxActionPill(
            label = label,
            primary = action !in setOf(InboxHandoffAction.DECLINED, InboxHandoffAction.CANCELLED),
            enabled = enabled && effectiveItem.allowsHandoff(action),
            modifier = Modifier.fillMaxWidth(),
        ) {
            actions.handoff(effectiveItem, action)
        }
    }
}
