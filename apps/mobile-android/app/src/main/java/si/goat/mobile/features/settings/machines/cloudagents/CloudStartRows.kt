package si.goat.mobile.features.settings.machines.cloudagents

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.UnfoldMore
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme

/** Account, repository, model and effort, one menu each. A row without a choice stays in its place and says why. */
@Composable
internal fun CloudStartChoices(state: CloudStartUiState, form: CloudStartForm, strings: CloudStartStrings, model: CloudStartModel) {
    val isOpen = !state.isStarting
    val choice = form.choice
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(GoatRadius.Card)).background(GoatTheme.colors.card)) {
        CloudStartRow(
            label = strings.account, value = form.account?.let { it.provider + " · " + it.name } ?: strings.chooseAccount, tag = "cloud-start-account",
            glyph = form.account?.driver, isGone = form.problem == "account_gone" || form.problem == "account_closed", isEnabled = isOpen,
            items = accountItems(form, strings, model),
        )
        CloudStartDivider()
        if (state.isHandoff) {
            CloudStartRow(strings.repository, shortRepository(state.place?.repository.orEmpty()), "cloud-start-repository")
            CloudStartDivider()
            CloudStartRow(strings.branch, state.place?.branch ?: strings.defaultBranch, "cloud-start-branch")
        } else {
            CloudStartRow(
                label = strings.repository, value = state.place?.let { shortRepository(it.repository) } ?: strings.noRepository, tag = "cloud-start-repository",
                isEnabled = isOpen && state.projects.isNotEmpty(), items = repositoryItems(state, strings, model),
            )
        }
        CloudStartDivider()
        CloudStartRow(
            label = strings.model, value = choice.model?.label ?: strings.byDefault, tag = "cloud-start-model", isGone = form.problem == "model_gone",
            isEnabled = isOpen && form.account != null,
            items = listOf(GoatMenuAction("default", strings.byDefault, { model.change(CloudStartChange.Model(null)) }, selected = choice.model == null)) +
                form.models.map { entry ->
                    GoatMenuAction("model-${entry.id}", entry.label, { model.change(CloudStartChange.Model(entry.id)) }, selected = choice.model?.id == entry.id)
                },
        )
        CloudStartDivider()
        CloudStartRow(
            label = strings.effort, value = effortValue(form, strings), tag = "cloud-start-effort", isGone = form.problem == "effort_gone",
            // An effort that is gone can still be changed back to the default.
            isEnabled = isOpen && (form.effortState == "choose" || form.problem == "effort_gone"),
            items = listOf(GoatMenuAction("default", strings.byDefault, { model.change(CloudStartChange.Effort(null)) }, selected = choice.effort == null)) +
                form.efforts.map { effort ->
                    GoatMenuAction("effort-${effort.value}", effort.label, { model.change(CloudStartChange.Effort(effort.value)) }, selected = choice.effort == effort.value)
                },
        )
    }
}

private fun accountItems(form: CloudStartForm, strings: CloudStartStrings, model: CloudStartModel): List<GoatMenuItem> =
    form.accounts.groupBy { it.provider }.map { (provider, accounts) ->
        GoatMenuGroup(
            id = provider, title = provider, inline = true,
            items = accounts.map { account ->
                GoatMenuAction(
                    id = "account-${account.ref.providerInstanceId}", title = account.name, onClick = { model.change(CloudStartChange.Account(account.ref)) },
                    subtitle = strings.standing(account.standing), enabled = account.available, selected = form.choice.account == account.ref,
                )
            },
        )
    }

private fun repositoryItems(state: CloudStartUiState, strings: CloudStartStrings, model: CloudStartModel): List<GoatMenuItem> =
    listOf(GoatMenuAction("none", strings.noRepository, { model.workIn(null) }, selected = state.place == null)) +
        state.projects.map { project ->
            GoatMenuAction(
                id = "project-${project.id}", title = project.title, onClick = { model.workIn(CloudStartPlace(project.repository)) },
                subtitle = shortRepository(project.repository), selected = state.place?.repository == project.repository,
            )
        }

private fun effortValue(form: CloudStartForm, strings: CloudStartStrings): String = when {
    form.problem == "effort_gone" -> form.unavailable.orEmpty()
    form.problem == "model_gone" -> strings.needsModel
    form.effortState == "choose" -> form.efforts.firstOrNull { it.value == form.choice.effort }?.label ?: strings.byDefault
    form.effortState == "needs_model" -> strings.needsModel
    else -> strings.noEfforts
}

/** Every repository here is on GitHub or cannot be used, so the host only takes room. */
private fun shortRepository(repository: String): String = repository.removePrefix("github.com/")

@Composable
private fun CloudStartDivider() = GoatHairline(Modifier.padding(start = GoatLayout.CardPadding))

/** The label and the chosen value. With large text the value goes under the label. Without [items] it cannot be changed. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CloudStartRow(
    label: String,
    value: String,
    tag: String,
    glyph: String? = null,
    isGone: Boolean = false,
    isEnabled: Boolean = false,
    items: List<GoatMenuItem> = emptyList(),
) {
    val colors = GoatTheme.colors
    var isExpanded by remember { mutableStateOf(false) }
    Box(Modifier.fillMaxWidth()) {
        FlowRow(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .then(if (items.isEmpty()) Modifier else Modifier.clickable(isEnabled, role = Role.DropdownList) { isExpanded = true })
                .testTag(tag)
                .padding(horizontal = GoatLayout.CardPadding, vertical = 10.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalArrangement = Arrangement.Center,
        ) {
            Text(
                label, Modifier.align(Alignment.CenterVertically).padding(end = 12.dp), style = MaterialTheme.typography.bodyLarge, color = colors.foreground,
            )
            Row(
                Modifier.align(Alignment.CenterVertically), horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                glyph?.let { GoatProviderGlyph(provider = it, size = 16.dp) }
                Text(
                    value, Modifier.weight(1f, fill = false), maxLines = 3, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge,
                    color = if (isGone) colors.danger else colors.foregroundMuted,
                )
                if (items.isNotEmpty() && isEnabled) {
                    Icon(Icons.Rounded.UnfoldMore, contentDescription = null, Modifier.size(18.dp), tint = colors.foregroundTertiary)
                }
            }
        }
        GoatMenu(expanded = isExpanded, onDismissRequest = { isExpanded = false }, items = items)
    }
}
