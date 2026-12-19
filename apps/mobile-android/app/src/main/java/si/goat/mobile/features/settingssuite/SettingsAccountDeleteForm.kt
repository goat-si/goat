package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Typed account deletion (RN SettingsAccountDeleteRouteScreen.tsx:212-390). The typed form is the confirmation:
 * RN shows no second dialog. Blocks come from [SettingsPages] so the copy stays in the tested model.
 */
@Composable
internal fun SettingsAccountDeleteForm(viewModel: SettingsSuiteViewModel, state: SettingsSuiteUiState) {
    val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return
    val account = snapshot.account
    val form = state.deletionForm
    val primary = SettingsAccountDeletion.primaryEnvironment(snapshot.environments)
    val colors = GoatTheme.colors
    val page = SettingsPages.build(SettingsRoute.ACCOUNT_DELETE, snapshot, state.pageUi())
    val inputsEnabled = deletionInputsEnabled(account, form, state.isMutating)
    val showProgress = deletionShowsProgress(account, form)
    val canSubmit = SettingsAccountDeletion.canSubmit(
        account,
        form,
        primary != null,
        primary?.penTarget != null,
        state.isMutating || account.deletionInFlight,
    )
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        page.sections.filter { it.title != DELETION_STEPS_TITLE }.forEachIndexed { index, section ->
            DeletionBlock(section, warning = index == 0 || section.title?.contains("active agent run") == true)
        }
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics(mergeDescendants = true) { contentDescription = ACKNOWLEDGE_LABEL }
                        .toggleable(
                            value = form.acknowledged,
                            enabled = inputsEnabled,
                            role = Role.Switch,
                        ) { viewModel.updateDeletionForm(form.copy(acknowledged = it)) },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        SettingsAccountDeletion.CHECKBOX,
                        modifier = Modifier.weight(1f).padding(end = 12.dp),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                    )
                    Switch(checked = form.acknowledged, onCheckedChange = null, enabled = inputsEnabled)
                }
                if (!account.deletionPending && account.email.trim().isNotEmpty()) {
                    OutlinedTextField(
                        value = form.email,
                        onValueChange = { viewModel.updateDeletionForm(form.copy(email = it)) },
                        enabled = inputsEnabled,
                        label = { Text(SettingsAccountDeletion.emailLabel(account.email)) },
                        placeholder = { Text(account.email) },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.None,
                            autoCorrectEnabled = false,
                            keyboardType = KeyboardType.Email,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .semantics { contentDescription = EMAIL_CONFIRM_LABEL },
                    )
                }
                OutlinedTextField(
                    value = form.phrase,
                    onValueChange = { viewModel.updateDeletionForm(form.copy(phrase = it)) },
                    enabled = inputsEnabled,
                    label = { Text(SettingsAccountDeletion.PHRASE_LABEL) },
                    placeholder = { Text(SettingsAccountDeletion.REQUIRED_PHRASE) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.Characters,
                        autoCorrectEnabled = false,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = PHRASE_CONFIRM_LABEL },
                )
            }
        }
        if (account.deletionSteps.isNotEmpty()) {
            DeletionStepsCard(account.deletionSteps)
        }
        Button(
            onClick = viewModel::submitDeletion,
            enabled = canSubmit,
            colors = ButtonDefaults.buttonColors(containerColor = colors.danger, contentColor = colors.onPrimary),
            modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
        ) {
            if (showProgress) {
                CircularProgressIndicator(
                    modifier = Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                    color = colors.foregroundMuted,
                )
                Spacer(Modifier.width(8.dp))
            }
            Text(
                SettingsAccountDeletion.buttonLabel(
                    pending = account.deletionPending,
                    submitting = form.submitting,
                    checking = account.deletionInFlight,
                ),
            )
        }
    }
}

/** True when email, phrase, and acknowledgement controls are editable (RN SettingsAccountDeleteRouteScreen.tsx:288,303,320). */
internal fun deletionInputsEnabled(
    account: SettingsAccountState,
    form: SettingsDeletionForm,
    isMutating: Boolean,
): Boolean = !form.submitting && !isMutating && !account.deletionInFlight

/** True when the delete button renders a progress indicator (RN SettingsAccountDeleteRouteScreen.tsx:374). */
internal fun deletionShowsProgress(
    account: SettingsAccountState,
    form: SettingsDeletionForm,
): Boolean = form.submitting || account.deletionInFlight

@Composable
private fun DeletionStepsCard(steps: List<SettingsDeletionStep>) {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(DELETION_STEPS_TITLE, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            steps.forEach { step ->
                val failed = step.status == "failed" || step.status == "error"
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        SettingsAccountDeletion.stepLabel(step.step),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foreground,
                    )
                    Text(
                        SettingsAccountDeletion.stepDetailText(step),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (failed) colors.danger else colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
private fun DeletionBlock(section: SettingsPageSection, warning: Boolean) {
    val colors = GoatTheme.colors
    Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            section.title?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.titleMedium,
                    color = if (warning) colors.danger else colors.foreground,
                )
            }
            section.controls.filterIsInstance<SettingsControl.Info>().forEach { line ->
                Text("\u2022 " + line.label, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
            section.footer?.let {
                Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
        }
    }
}

/** RN accessibilityLabel of the acknowledgement Switch (SettingsAccountDeleteRouteScreen.tsx:285). */
private const val ACKNOWLEDGE_LABEL = "Confirm permanent account deletion"
private const val EMAIL_CONFIRM_LABEL = "Account email confirmation"
private const val PHRASE_CONFIRM_LABEL = "Type DELETE ACCOUNT"
private const val DELETION_STEPS_TITLE = "Deletion steps"
