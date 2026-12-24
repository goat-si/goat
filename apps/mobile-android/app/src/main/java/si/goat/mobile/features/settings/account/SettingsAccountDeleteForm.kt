package si.goat.mobile.features.settings.account

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsAccountDeletion
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.target
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.SettingsDeletionForm
import si.goat.mobile.features.settings.SettingsDeletionStep
import si.goat.mobile.features.settings.pages.SettingsPageSection
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.pages.page
import si.goat.mobile.features.settings.pages.section
import si.goat.mobile.features.settings.pages.SettingsSwitch

/**
 * Typed account deletion (RN SettingsAccountDeleteRouteScreen.tsx:212-390). The typed form is the confirmation:
 * RN shows no second dialog. Blocks come from [SettingsPages] so the copy stays in the tested model.
 */
@Composable
internal fun SettingsAccountDeleteForm(viewModel: SettingsSuiteViewModel, state: SettingsSuiteUiState, actions: SettingsActions) {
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

    // Clear stale typed values on fresh visit unless a deletion is currently in flight.
    LaunchedEffect(Unit) {
        if (!account.deletionInFlight && !form.submitting && (form.email.isNotEmpty() || form.phrase.isNotEmpty() || form.acknowledged)) {
            viewModel.updateDeletionForm(SettingsDeletionForm())
        }
    }

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        val (onWebsite, blocks) = page.sections.filter { it.title != DELETION_STEPS_TITLE }.partition { section -> section.controls.any { it.id == SettingsControlIds.ACCOUNT_DELETE_WEBSITE } }
        if (onWebsite.isNotEmpty()) AccountDeletionWebsiteCard(actions)
        blocks.forEachIndexed { index, section ->
            val isActiveRunsWarning = section.controls.isEmpty() && section.footer != null && index > 0
            val isBeforeDelete = index == 0
            DeletionBlock(
                section = section,
                warning = isBeforeDelete || isActiveRunsWarning || section.title?.contains("active agent run", ignoreCase = true) == true,
                showWarningIcon = isBeforeDelete,
            )
        }
        Surface(
            color = colors.card,
            shape = RoundedCornerShape(GoatRadius.Card),
            modifier = Modifier
                .fillMaxWidth()
                .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
        ) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                val acknowledgeLabel = localizedSettingsText(ACKNOWLEDGE_LABEL)
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics(mergeDescendants = true) { contentDescription = acknowledgeLabel }
                        .toggleable(
                            value = form.acknowledged,
                            enabled = inputsEnabled,
                            role = Role.Switch,
                        ) { viewModel.updateDeletionForm(form.copy(acknowledged = it)) },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        localizedSettingsText(SettingsAccountDeletion.CHECKBOX),
                        modifier = Modifier.weight(1f).padding(end = 12.dp),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                    )
                    SettingsSwitch(checked = form.acknowledged, onCheckedChange = null, enabled = inputsEnabled)
                }
                if (!account.deletionPending && account.email.trim().isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = localizedSettingsText(SettingsAccountDeletion.emailLabel(account.email)),
                            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, fontWeight = FontWeight.Medium),
                            color = colors.foreground,
                        )
                        val emailConfirmLabel = localizedSettingsText(EMAIL_CONFIRM_LABEL)
                        OutlinedTextField(
                            value = form.email,
                            onValueChange = { viewModel.updateDeletionForm(form.copy(email = it)) },
                            enabled = inputsEnabled,
                            placeholder = { Text(account.email) },
                            singleLine = true,
                            shape = RoundedCornerShape(12.dp),
                            keyboardOptions = KeyboardOptions(
                                capitalization = KeyboardCapitalization.None,
                                autoCorrectEnabled = false,
                                keyboardType = KeyboardType.Email,
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .semantics { contentDescription = emailConfirmLabel },
                        )
                    }
                }
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        text = localizedSettingsText(SettingsAccountDeletion.PHRASE_LABEL),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                    )
                    val phraseConfirmLabel = localizedSettingsText(PHRASE_CONFIRM_LABEL)
                    OutlinedTextField(
                        value = form.phrase,
                        onValueChange = { viewModel.updateDeletionForm(form.copy(phrase = it)) },
                        enabled = inputsEnabled,
                        placeholder = { Text(SettingsAccountDeletion.REQUIRED_PHRASE) },
                        singleLine = true,
                        shape = RoundedCornerShape(12.dp),
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.Characters,
                            autoCorrectEnabled = false,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .semantics { contentDescription = phraseConfirmLabel },
                    )
                }
            }
        }
        if (account.deletionSteps.isNotEmpty()) {
            DeletionStepsCard(account.deletionSteps)
        }
        state.actionErrorMessage?.takeIf { it.isNotBlank() }?.let { err ->
            Surface(
                color = colors.card,
                shape = RoundedCornerShape(GoatRadius.Card),
                modifier = Modifier
                    .fillMaxWidth()
                    .border(GoatLayout.BorderWidth, colors.dangerBorder, RoundedCornerShape(GoatRadius.Card)),
            ) {
                Text(
                    text = localizedSettingsText(err),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.danger,
                    modifier = Modifier.padding(14.dp),
                )
            }
        }
        Surface(
            color = if (canSubmit) colors.dangerSurface else colors.groupedCard,
            shape = RoundedCornerShape(GoatRadius.Card),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .then(
                    if (canSubmit) {
                        Modifier.border(GoatLayout.BorderWidth, colors.dangerBorder, RoundedCornerShape(GoatRadius.Card))
                    } else {
                        Modifier
                    },
                )
                .alpha(if (canSubmit || showProgress) 1f else 0.6f)
                .clickable(enabled = canSubmit, role = Role.Button, onClick = viewModel::submitDeletion),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center,
            ) {
                if (showProgress) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                        color = colors.danger,
                    )
                    Spacer(Modifier.width(8.dp))
                }
                Text(
                    text = localizedSettingsText(
                        SettingsAccountDeletion.buttonLabel(
                            pending = account.deletionPending,
                            submitting = form.submitting,
                            checking = account.deletionInFlight,
                        ),
                    ),
                    style = MaterialTheme.typography.labelLarge.copy(fontSize = 15.sp, fontWeight = FontWeight.SemiBold),
                    color = if (canSubmit || showProgress) colors.danger else colors.foregroundMuted,
                )
            }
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

/** The way to delete the account that works without a computer. */
@Composable
internal fun AccountDeletionWebsiteCard(actions: SettingsActions) {
    val action = deletionOnWebsite().controls.filterIsInstance<SettingsControl.Action>().single()
    val target = (action.effect as SettingsActionEffect.External).target()?.takeIf(actions.canOpen) ?: return
    val colors = GoatTheme.colors
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatRadius.Card),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(localizedSettingsText(action.subtitle.orEmpty()), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
            Surface(
                onClick = { actions.open(target) },
                color = colors.dangerSurface,
                shape = RoundedCornerShape(GoatRadius.Card),
                border = BorderStroke(GoatLayout.BorderWidth, colors.dangerBorder),
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).semantics { role = Role.Button },
            ) {
                Text(
                    localizedSettingsText(action.label),
                    Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                    style = MaterialTheme.typography.labelLarge.copy(fontSize = 15.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.danger,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }
}

@Composable
private fun DeletionStepsCard(steps: List<SettingsDeletionStep>) {
    val colors = GoatTheme.colors
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatRadius.Card),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, colors.border, RoundedCornerShape(GoatRadius.Card)),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                localizedSettingsText(DELETION_STEPS_TITLE),
                style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
            )
            steps.forEach { step ->
                val failed = step.status == "failed" || step.status == "error"
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        localizedSettingsText(SettingsAccountDeletion.stepLabel(step.step)),
                        style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                        color = colors.foreground,
                    )
                    Text(
                        localizedSettingsText(SettingsAccountDeletion.stepDetailText(step)),
                        style = MaterialTheme.typography.bodySmall.copy(
                            fontSize = 13.sp,
                            fontWeight = if (failed) FontWeight.SemiBold else FontWeight.Normal,
                        ),
                        color = if (failed) colors.danger else colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
private fun DeletionBlock(section: SettingsPageSection, warning: Boolean, showWarningIcon: Boolean) {
    val colors = GoatTheme.colors
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatRadius.Card),
        modifier = Modifier
            .fillMaxWidth()
            .border(GoatLayout.BorderWidth, if (warning) colors.dangerBorder else colors.border, RoundedCornerShape(GoatRadius.Card)),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            section.title?.let { title ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (showWarningIcon) {
                        Icon(
                            imageVector = Icons.Outlined.WarningAmber,
                            contentDescription = null,
                            tint = colors.danger,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    Text(
                        localizedSettingsText(title),
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                        color = if (warning) colors.danger else colors.foreground,
                    )
                }
            }
            section.controls.filterIsInstance<SettingsControl.Info>().forEach { line ->
                Text(
                    "\u2022 " + localizedSettingsText(line.label),
                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                    color = colors.foregroundMuted,
                )
            }
            section.footer?.let {
                Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp), color = colors.foregroundMuted)
            }
        }
    }
}

/** RN accessibilityLabel of the acknowledgement Switch (SettingsAccountDeleteRouteScreen.tsx:285). */
private const val ACKNOWLEDGE_LABEL = "Confirm permanent account deletion"
private const val EMAIL_CONFIRM_LABEL = "Account email confirmation"
private const val PHRASE_CONFIRM_LABEL = "Type DELETE ACCOUNT"
private const val DELETION_STEPS_TITLE = "Deletion steps"
