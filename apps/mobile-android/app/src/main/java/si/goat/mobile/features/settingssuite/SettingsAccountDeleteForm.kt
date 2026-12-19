package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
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
 * Typed account deletion (RN SettingsAccountDeleteRouteScreen.tsx). The typed form is the confirmation:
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
    val canSubmit = SettingsAccountDeletion.canSubmit(
        account,
        form,
        primary != null,
        primary?.penTarget != null,
        state.isMutating,
    )
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        page.sections.forEachIndexed { index, section ->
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
                            enabled = !form.submitting && !state.isMutating,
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
                    Switch(checked = form.acknowledged, onCheckedChange = null)
                }
                if (!account.deletionPending && account.email.trim().isNotEmpty()) {
                    OutlinedTextField(
                        value = form.email,
                        onValueChange = { viewModel.updateDeletionForm(form.copy(email = it)) },
                        label = { Text(SettingsAccountDeletion.emailLabel(account.email)) },
                        placeholder = { Text(account.email) },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.None,
                            autoCorrectEnabled = false,
                            keyboardType = KeyboardType.Email,
                        ),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                OutlinedTextField(
                    value = form.phrase,
                    onValueChange = { viewModel.updateDeletionForm(form.copy(phrase = it)) },
                    label = { Text(SettingsAccountDeletion.PHRASE_LABEL) },
                    placeholder = { Text(SettingsAccountDeletion.REQUIRED_PHRASE) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.Characters,
                        autoCorrectEnabled = false,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )
                Button(
                    onClick = viewModel::submitDeletion,
                    enabled = canSubmit,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.danger, contentColor = colors.onPrimary),
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(SettingsAccountDeletion.buttonLabel(account.deletionPending, form.submitting, account.deletionInFlight && form.submitting))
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
