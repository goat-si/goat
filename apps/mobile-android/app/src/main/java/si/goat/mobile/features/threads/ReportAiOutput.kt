package si.goat.mobile.features.threads

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFormSheetBack
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.sheet

/** Opens [url] in the browser, or says that no app can. */
internal fun openWebPage(context: Context, browser: UriHandler, url: String) {
    if (runCatching { browser.openUri(url) }.isFailure) Toast.makeText(context, R.string.b25_a4_link_failed, Toast.LENGTH_LONG).show()
}

/** The contact address on https://trygoat.ai/support/, for a report that could not be sent. */
internal const val AI_REPORT_EMAIL = "jun@lidgeai.com"

/** The report as an email: only what the person chose and typed, the provider and the version of the app. Never the response. */
internal fun aiReportText(context: Context, reason: AiReportReason, details: String, provider: String?): String = listOfNotNull(
    context.getString(R.string.b28_report_action),
    context.getString(R.string.b33_report_line_reason, context.getString(reason.label)),
    reportNote(details).takeIf { it.isNotEmpty() }?.let { context.getString(R.string.b33_report_line_details, it) },
    provider?.let { context.getString(R.string.b33_report_line_provider, it) },
    context.getString(R.string.b33_report_line_app, BuildConfig.VERSION_NAME),
).joinToString("\n")

private fun mailLink(subject: String, body: String): String =
    "mailto:$AI_REPORT_EMAIL?subject=${Uri.encode(subject)}&body=${Uri.encode(body)}"

private enum class ReportPhase { WRITING, SENDING, FAILED, SENT, COPYING }

/** Opens a report from a row of a [ReportAiOutputHost]. The report is not part of the row, which goes when the chat scrolls on. */
internal val LocalAiReportOpener = staticCompositionLocalOf<() -> Unit> { { error("No ReportAiOutputHost") } }

@Composable
internal fun ReportAiOutputHost(content: @Composable () -> Unit) {
    var isReporting by rememberSaveable { mutableStateOf(false) }
    val open = remember { { isReporting = true } }
    CompositionLocalProvider(LocalAiReportOpener provides open, content = content)
    if (isReporting) ReportAiOutputDialog(onDismiss = { isReporting = false })
}

/** The name the message menus know it by. */
@Composable
internal fun ReportAiOutputDialog(onDismiss: () -> Unit) {
    val findProvider = LocalAiReportProvider.current
    // A model picked later says nothing about the response.
    val provider = remember { findProvider() }
    ReportAiOutputSheet(provider, onDismiss)
}

/**
 * Reporting what an AI wrote, without leaving the app, as Google Play's AI-Generated Content policy wants it: a reason, words of one's
 * own and consent. It goes to GOAT. A report that could not be sent keeps its words and can go by email.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ReportAiOutputSheet(provider: String?, onDismiss: () -> Unit, sender: AiReportSender = remember { AiReportServer() }) {
    var reason by rememberSaveable { mutableStateOf<AiReportReason?>(null) }
    var details by rememberSaveable { mutableStateOf("") }
    var agrees by rememberSaveable { mutableStateOf(false) }
    var phase by rememberSaveable { mutableStateOf(ReportPhase.WRITING) }
    var reportId by rememberSaveable { mutableStateOf(AiOutputReport.newId()) }
    /** What was sent under [reportId]. */
    var tried by rememberSaveable { mutableStateOf("") }
    val context = LocalContext.current
    val mail = LocalUriHandler.current
    val chosen = reason
    fun edit(change: () -> Unit) {
        change()
        phase = ReportPhase.WRITING
    }
    // The server answers a known id with the first report, so changed words need a new one.
    fun send(about: AiReportReason) {
        val words = "${about.wire} ${reportNote(details)}"
        if (tried.isNotEmpty() && tried != words) reportId = AiOutputReport.newId()
        tried = words
        phase = ReportPhase.SENDING
    }
    // A phone that is turned meanwhile sends the same report again, and it counts once.
    LaunchedEffect(phase) {
        if (phase != ReportPhase.SENDING || chosen == null) return@LaunchedEffect
        val isReceived = sender.send(AiOutputReport.of(chosen, details, provider, context.resources, reportId))
        phase = if (isReceived) ReportPhase.SENT else ReportPhase.FAILED
    }
    val isWriting = phase != ReportPhase.SENT && phase != ReportPhase.COPYING
    val form = rememberGoatFormSheet(isDirty = isWriting && details.isNotBlank(), onClose = onDismiss)
    GoatModalSheet(
        onDismissRequest = onDismiss,
        sheetState = form.state,
        properties = form.properties,
        title = stringResource(if (phase == ReportPhase.COPYING) R.string.b33_report_ready_title else R.string.b28_report_action),
    ) {
        GoatFormSheetBack(form)
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(start = GoatLayout.ScreenHorizontalPadding, end = GoatLayout.ScreenHorizontalPadding, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            when {
                phase == ReportPhase.SENT -> ReportSent(onDismiss)
                phase == ReportPhase.COPYING && chosen != null -> ReportReady(aiReportText(context, chosen, details, provider), onDismiss)
                else -> ReportForm(
                    phase = phase,
                    reason = chosen, onReason = { edit { reason = it } },
                    details = details, onDetails = { edit { details = it.takeCodePoints(MAX_AI_REPORT_DETAILS) } },
                    agrees = agrees, onAgrees = { agrees = it },
                    onCancel = form.close,
                    onSend = { if (chosen != null && agrees) send(chosen) },
                    onMail = {
                        if (chosen != null) {
                            val link = mailLink(context.getString(R.string.b28_report_action), aiReportText(context, chosen, details, provider))
                            if (runCatching { mail.openUri(link) }.isFailure) phase = ReportPhase.COPYING
                        }
                    },
                )
            }
        }
    }
}

@Composable
private fun ReportForm(
    phase: ReportPhase,
    reason: AiReportReason?, onReason: (AiReportReason) -> Unit,
    details: String, onDetails: (String) -> Unit,
    agrees: Boolean, onAgrees: (Boolean) -> Unit,
    onCancel: () -> Unit, onSend: () -> Unit, onMail: () -> Unit,
) {
    val colors = GoatTheme.colors
    val canEdit = phase != ReportPhase.SENDING
    Text(stringResource(R.string.b33_report_intro), style = GoatType.Body, color = colors.foregroundMuted)
    Column(Modifier.fillMaxWidth().selectableGroup()) {
        for (option in AiReportReason.entries) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatLayout.MinTouchTarget)
                    .selectable(selected = option == reason, enabled = canEdit, role = Role.RadioButton, onClick = { onReason(option) }),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                RadioButton(
                    selected = option == reason, onClick = null,
                    colors = RadioButtonDefaults.colors(selectedColor = colors.foreground, unselectedColor = colors.foregroundMuted),
                )
                Text(stringResource(option.label), style = GoatType.Body, color = colors.foreground)
            }
        }
    }
    GoatTextField(
        value = details, onValueChange = onDetails, placeholder = stringResource(R.string.b33_report_details_hint),
        enabled = canEdit, singleLine = false, minLines = 3, maxLines = 6, contentDescription = stringResource(R.string.b33_report_details),
    )
    Text(stringResource(R.string.b33_report_contents), style = GoatType.Caption, color = colors.foregroundMuted)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .toggleable(value = agrees, enabled = canEdit, role = Role.Checkbox, onValueChange = onAgrees),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Checkbox(
            checked = agrees, onCheckedChange = null,
            colors = CheckboxDefaults.colors(checkedColor = colors.foreground, uncheckedColor = colors.foregroundMuted, checkmarkColor = colors.sheet),
        )
        Text(stringResource(R.string.b33_report_consent), style = GoatType.Body, color = colors.foreground)
    }
    if (phase == ReportPhase.FAILED) {
        Text(
            stringResource(R.string.b33_report_not_sent), style = GoatType.Body, color = colors.danger,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        GoatPrimaryButton(
            stringResource(if (canEdit) R.string.b33_report_send else R.string.b33_report_sending),
            onClick = onSend, enabled = canEdit && reason != null && agrees, fullWidth = true,
        )
        if (phase == ReportPhase.FAILED) GoatSecondaryButton(stringResource(R.string.b33_report_by_mail), onClick = onMail, enabled = agrees, fullWidth = true)
        GoatSecondaryButton(stringResource(R.string.action_cancel), onClick = onCancel, fullWidth = true)
    }
}

@Composable
private fun ReportSent(onDone: () -> Unit) {
    Text(
        stringResource(R.string.b33_report_sent), style = GoatType.Body, color = GoatTheme.colors.foreground,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
    GoatSecondaryButton(stringResource(R.string.b33_report_done), onClick = onDone, fullWidth = true)
}

@Composable
private fun ReportReady(report: String, onDone: () -> Unit) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    var isCopied by rememberSaveable { mutableStateOf(false) }
    Text(
        stringResource(R.string.b33_report_ready_body, AI_REPORT_EMAIL),
        style = GoatType.Body, color = colors.foreground,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
    SelectionContainer { Text(report, style = GoatType.Body, color = colors.foregroundMuted) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        GoatPrimaryButton(
            text = stringResource(if (isCopied) R.string.b33_report_copied else R.string.b33_report_copy),
            onClick = {
                val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                isCopied = clipboard != null && runCatching { clipboard.setPrimaryClip(ClipData.newPlainText("AI output report", report)) }.isSuccess
            },
            fullWidth = true,
        )
        GoatSecondaryButton(stringResource(R.string.b33_report_done), onClick = onDone, fullWidth = true)
    }
}
