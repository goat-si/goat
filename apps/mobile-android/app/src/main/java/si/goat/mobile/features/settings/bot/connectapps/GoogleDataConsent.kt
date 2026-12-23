package si.goat.mobile.features.settings.bot.connectapps

import androidx.annotation.StringRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType

/** The page trygoat.ai serves. The shorter /privacy answers 404 (checked 2026-12-23). */
internal const val PRIVACY_POLICY_URL = "https://trygoat.ai/privacy-policy"

/** What kind of content the app holds, in the words of the sentence it is used in. */
@get:StringRes
private val ConnectApp.contentRes: Int
    get() = when (id) {
        "gmail" -> R.string.connect_apps_content_mail
        "google-calendar" -> R.string.connect_apps_content_calendar
        "google-drive" -> R.string.connect_apps_content_files
        "google-docs" -> R.string.connect_apps_content_documents
        "google-sheets" -> R.string.connect_apps_content_sheets
        "google-slides" -> R.string.connect_apps_content_slides
        else -> R.string.connect_apps_content_other
    }

/** Korean names that end in a consonant take a different ending for "to". Every other language has one form. */
private val CLOSED_ENDINGS = setOf("Anthropic", "Amazon Bedrock")

/**
 * The question before Google data may go to an AI provider. A personal plan needs the box, which starts empty and holds the button
 * back. An API or business plan needs only the button. A Gemini key without known billing cannot be agreed to. Where the computer takes
 * the person's word that it is a paid key, that word comes first ([onPaidKey]) and the question itself after it. Back, a tap outside and
 * Cancel all call [onCancel]; only the button calls [onAgree].
 */
@Composable
internal fun GoogleDataConsent(app: ConnectApp, recipient: AiRecipient, onAgree: () -> Unit, onCancel: () -> Unit, onPaidKey: () -> Unit, onChooseAi: (() -> Unit)?) {
    Dialog(onDismissRequest = onCancel, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        val colors = GoatTheme.colors
        val uri = LocalUriHandler.current
        val blocked = recipient.branch == AiTransferBranch.BLOCKED
        val paidKey = blocked && recipient.canAttestPaidKey
        val needsBox = recipient.branch == AiTransferBranch.PERSONAL_PLAN_CONFIRM || paidKey
        // Kept nowhere: another provider, account or plan starts with an empty box again.
        var ticked by remember(app.id, recipient) { mutableStateOf(false) }
        val title = if (blocked) stringResource(R.string.connect_apps_blocked_title) else stringResource(R.string.connect_apps_consent_title, recipient.aiName ?: stringResource(R.string.connect_apps_ai_chosen))
        Surface(
            Modifier.safeDrawingPadding().padding(16.dp).widthIn(max = 480.dp).semantics { paneTitle = title },
            shape = RoundedCornerShape(GoatRadius.PairingCard), color = colors.card, tonalElevation = 0.dp,
        ) {
            Column(Modifier.padding(vertical = 20.dp)) {
                Column(
                    Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    PageTitle(title)
                    Text(consentBody(app, recipient), style = GoatType.Body, color = colors.foreground)
                    if (paidKey) {
                        Text(stringResource(R.string.connect_apps_paid_key_unverified), style = GoatType.Body, color = colors.foreground)
                        Text(stringResource(R.string.connect_apps_paid_key_free_terms), style = GoatType.Body, color = colors.foreground)
                    }
                    if (needsBox) {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget).toggleable(ticked, role = Role.Checkbox, onValueChange = { ticked = it }),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Checkbox(
                                checked = ticked, onCheckedChange = null,
                                colors = CheckboxDefaults.colors(checkedColor = colors.primary, checkmarkColor = colors.onPrimary, uncheckedColor = colors.foregroundMuted),
                            )
                            Text(stringResource(if (paidKey) R.string.connect_apps_paid_key_check else R.string.connect_apps_consent_check), Modifier.weight(1f), style = GoatType.Body, color = colors.foreground)
                        }
                    }
                }
                Column(Modifier.padding(start = 20.dp, end = 20.dp, top = 14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (blocked) {
                        if (paidKey) GoatPrimaryButton(stringResource(R.string.connect_apps_paid_key_confirm), enabled = ticked, fullWidth = true, onClick = onPaidKey)
                        if (onChooseAi != null) {
                            val label = stringResource(R.string.connect_apps_consent_choose_ai)
                            if (paidKey) GoatSecondaryButton(label, fullWidth = true, onClick = onChooseAi) else GoatPrimaryButton(label, fullWidth = true, onClick = onChooseAi)
                        }
                        GoatSecondaryButton(stringResource(R.string.connect_apps_close), fullWidth = true, onClick = onCancel)
                    } else {
                        if (needsBox) recipient.trainingHelpUrl?.let { url ->
                            GoatSecondaryButton(stringResource(R.string.connect_apps_consent_how), fullWidth = true, onClick = { runCatching { uri.openUri(url) } })
                        }
                        GoatPrimaryButton(stringResource(R.string.connect_apps_consent_agree), enabled = ticked || !needsBox, fullWidth = true, onClick = onAgree)
                        GoatSecondaryButton(stringResource(R.string.connect_apps_consent_cancel), fullWidth = true, onClick = onCancel)
                    }
                    Box(
                        Modifier.align(Alignment.CenterHorizontally).heightIn(min = GoatLayout.MinTouchTarget)
                            .clickable(role = Role.Button) { runCatching { uri.openUri(PRIVACY_POLICY_URL) } }.padding(horizontal = 12.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(stringResource(R.string.connect_apps_consent_privacy), style = GoatType.Caption, color = colors.foregroundMuted, textAlign = TextAlign.Center, textDecoration = TextDecoration.Underline)
                    }
                }
            }
        }
    }
}

@Composable
private fun consentBody(app: ConnectApp, recipient: AiRecipient): String {
    if (recipient.branch == AiTransferBranch.BLOCKED) return when (recipient.blockReason ?: AiBlockReason.UNKNOWN) {
        AiBlockReason.GEMINI_KEY_BILLING -> stringResource(R.string.connect_apps_blocked_gemini_key)
        AiBlockReason.ANTIGRAVITY_PERSONAL -> stringResource(R.string.connect_apps_blocked_antigravity)
        AiBlockReason.PROVIDER_TRAINING -> stringResource(R.string.connect_apps_blocked_provider, recipient.aiName ?: stringResource(R.string.connect_apps_ai_chosen))
        AiBlockReason.GEMINI_KEY_POSSIBLE -> stringResource(R.string.connect_apps_blocked_gemini_possible)
        AiBlockReason.UNKNOWN -> stringResource(R.string.connect_apps_blocked_unknown)
    }
    val company = recipient.company ?: stringResource(R.string.connect_apps_ai_company)
    val to = stringResource(if (company in CLOSED_ENDINGS) R.string.connect_apps_consent_to_closed else R.string.connect_apps_consent_to, company)
    val body = if (recipient.branch == AiTransferBranch.PERSONAL_PLAN_CONFIRM) R.string.connect_apps_consent_personal else R.string.connect_apps_consent_commercial
    return stringResource(body, stringResource(app.contentRes), to)
}
