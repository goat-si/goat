package si.goat.mobile.features.settings.provideraccounts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatProfileColorSwatch
import si.goat.mobile.designsystem.components.providerAccentColorOrNull
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.threads.PROVIDER_ACCOUNT_COLORS

/** Add, edit and remove dialogs of Settings > Provider accounts. */
@Composable
internal fun ProviderAccountDialogs(state: ProviderAccountsUiState, controller: ProviderAccountsController) {
    state.editor?.let { ProviderAccountEditorDialog(it, controller) }
    state.removal?.let { ProviderAccountRemovalDialog(it, controller) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ProviderAccountEditorDialog(editor: ProviderAccountEditor, controller: ProviderAccountsController) {
    val colors = GoatTheme.colors
    val adding = editor.record == null
    val canSave = !editor.saving
    // The first account shows a dot only beside others, and a colour set on the computer wins over one picked here.
    val offersColor = adding || (editor.record?.wireAccentColor == null && (editor.record?.hasSiblings == true || editor.record?.isAccountRemovable == true))
    AlertDialog(
        onDismissRequest = controller::dismissEditor,
        containerColor = colors.card,
        title = {
            Text(
                localizedSettingsText(if (adding) "Add another account" else "Edit account"),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        },
        text = {
            Column(modifier = Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(editor.place(), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                OutlinedTextField(
                    value = editor.name,
                    onValueChange = controller::changeName,
                    label = { Text(localizedSettingsText("Name")) },
                    placeholder = editor.record?.accountName?.let { name -> { Text(name) } },
                    enabled = !editor.saving,
                    singleLine = true,
                    isError = editor.error != null,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { if (canSave) controller.save() }),
                    modifier = Modifier.fillMaxWidth(),
                )
                if (adding) {
                    Text(localizedSettingsText("Name is optional. The account name appears after sign-in."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (offersColor) {
                    Text(stringResource(R.string.bot_profile_color), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                    FlowRow(modifier = Modifier.selectableGroup()) {
                        GoatProfileColorSwatch(
                            label = localizedSettingsText("Automatic color"), color = null, checked = editor.accent == null,
                            enabled = !editor.saving, onClick = { controller.changeAccent(null) },
                        )
                        PROVIDER_ACCOUNT_COLORS.forEach { hex ->
                            GoatProfileColorSwatch(
                                label = "${stringResource(R.string.bot_profile_color)} $hex", color = providerAccentColorOrNull(hex),
                                checked = editor.accent.equals(hex, ignoreCase = true), enabled = !editor.saving, onClick = { controller.changeAccent(hex) },
                            )
                        }
                    }
                    Text(localizedSettingsText("The color is kept on this phone."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                editor.error?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.danger) }
            }
        },
        dismissButton = {
            TextButton(onClick = controller::dismissEditor, enabled = !editor.saving, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(localizedSettingsText("Cancel"), color = colors.foregroundMuted)
            }
        },
        confirmButton = {
            TextButton(onClick = controller::save, enabled = canSave, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(
                    when {
                        editor.saving -> localizedSettingsText("Saving…")
                        adding -> stringResource(R.string.b25_conn_account_add)
                        else -> localizedSettingsText("Save")
                    },
                    color = if (canSave) colors.foreground else colors.foregroundTertiary,
                )
            }
        },
    )
}

@Composable
private fun ProviderAccountRemovalDialog(removal: ProviderAccountRemoval, controller: ProviderAccountsController) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = controller::cancelRemove,
        containerColor = colors.card,
        title = { Text(localizedSettingsText("Remove ${removal.record.displayName}?"), style = MaterialTheme.typography.titleLarge, color = colors.foreground) },
        text = {
            Text(
                localizedSettingsText("This deletes the account's settings and sign-in on ${removal.environmentLabel}."),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        },
        dismissButton = {
            TextButton(onClick = controller::cancelRemove, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(localizedSettingsText("Cancel"), color = colors.foregroundMuted)
            }
        },
        confirmButton = {
            TextButton(onClick = controller::confirmRemove, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(localizedSettingsText("Remove"), color = colors.danger)
            }
        },
    )
}
