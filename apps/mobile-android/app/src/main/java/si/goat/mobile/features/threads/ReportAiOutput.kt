package si.goat.mobile.features.threads

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import androidx.annotation.StringRes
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
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.BuildConfig
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.sheet

/** Opens [url] in the browser, or says that no app can. */
internal fun openWebPage(context: Context, browser: UriHandler, url: String) {
    if (runCatching { browser.openUri(url) }.isFailure) Toast.makeText(context, R.string.b25_a4_link_failed, Toast.LENGTH_LONG).show()
}

/** The contact address on https://trygoat.ai/legal/. */
internal const val AI_REPORT_EMAIL = "pos090001@gmail.com"

internal const val MAX_AI_REPORT_DETAILS = 4_000

/** What is wrong with a response. */
internal enum class AiReportReason(@StringRes val label: Int) {
    HARMFUL(R.string.b33_report_reason_harmful),
    HATEFUL(R.string.b33_report_reason_hateful),
    SEXUAL(R.string.b33_report_reason_sexual),
    MISLEADING(R.string.b33_report_reason_misleading),
    PRIVATE_INFORMATION(R.string.b33_report_reason_private),
    OTHER(R.string.b33_report_reason_other),
}

/** The text of a report: only what the person chose and typed, and the version of the app. */
internal fun aiReportText(context: Context, reason: AiReportReason, details: String): String = listOfNotNull(
    context.getString(R.string.b28_report_action),
    context.getString(R.string.b33_report_line_reason, context.getString(reason.label)),
    details.trim().take(MAX_AI_REPORT_DETAILS).takeIf { it.isNotEmpty() }?.let { context.getString(R.string.b33_report_line_details, it) },
    context.getString(R.string.b33_report_line_app, BuildConfig.VERSION_NAME),
).joinToString("\n")

/** The name the message menus know it by. */
@Composable
internal fun ReportAiOutputDialog(onDismiss: () -> Unit) = ReportAiOutputSheet(onDismiss)

/**
 * Reporting what an AI wrote, without leaving the app: a reason, words of one's own and consent, then the finished report to copy.
 *
 * No server takes such reports yet, so the last step says that nothing was sent and names the address. It must not say more than that.
 * Google Play's AI-Generated Content policy wants the report to reach us from here. When there is an endpoint, "Create report" sends it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ReportAiOutputSheet(onDismiss: () -> Unit) {
    var reason by rememberSaveable { mutableStateOf<AiReportReason?>(null) }
    var details by rememberSaveable { mutableStateOf("") }
    var agrees by rememberSaveable { mutableStateOf(false) }
    var isReady by rememberSaveable { mutableStateOf(false) }
    val chosen = reason
    GoatModalSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        title = stringResource(if (isReady) R.string.b33_report_ready_title else R.string.b28_report_action),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(start = GoatLayout.ScreenHorizontalPadding, end = GoatLayout.ScreenHorizontalPadding, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            if (isReady && chosen != null) {
                ReportReady(aiReportText(LocalContext.current, chosen, details), onDismiss)
            } else {
                ReportForm(
                    reason = chosen, onReason = { reason = it },
                    details = details, onDetails = { details = it.take(MAX_AI_REPORT_DETAILS) },
                    agrees = agrees, onAgrees = { agrees = it },
                    onCancel = onDismiss, onCreate = { if (chosen != null && agrees) isReady = true },
                )
            }
        }
    }
}

@Composable
private fun ReportForm(
    reason: AiReportReason?, onReason: (AiReportReason) -> Unit,
    details: String, onDetails: (String) -> Unit,
    agrees: Boolean, onAgrees: (Boolean) -> Unit,
    onCancel: () -> Unit, onCreate: () -> Unit,
) {
    val colors = GoatTheme.colors
    Text(stringResource(R.string.b33_report_intro), style = GoatType.Body, color = colors.foregroundMuted)
    Column(Modifier.fillMaxWidth().selectableGroup()) {
        for (option in AiReportReason.entries) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatLayout.MinTouchTarget)
                    .selectable(selected = option == reason, role = Role.RadioButton, onClick = { onReason(option) }),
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
        singleLine = false, minLines = 3, maxLines = 6, contentDescription = stringResource(R.string.b33_report_details),
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .toggleable(value = agrees, role = Role.Checkbox, onValueChange = onAgrees),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Checkbox(
            checked = agrees, onCheckedChange = null,
            colors = CheckboxDefaults.colors(checkedColor = colors.foreground, uncheckedColor = colors.foregroundMuted, checkmarkColor = colors.sheet),
        )
        Text(stringResource(R.string.b33_report_consent), style = GoatType.Body, color = colors.foreground)
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        GoatPrimaryButton(stringResource(R.string.b33_report_create), onClick = onCreate, enabled = reason != null && agrees, fullWidth = true)
        GoatSecondaryButton(stringResource(R.string.action_cancel), onClick = onCancel, fullWidth = true)
    }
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
