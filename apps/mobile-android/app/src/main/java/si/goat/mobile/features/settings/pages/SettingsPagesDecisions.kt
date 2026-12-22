package si.goat.mobile.features.settings.pages

import si.goat.mobile.features.settings.SettingsDecisionState
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteSnapshot

/**
 * Decision inbox page (RN apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:61-245).
 */
internal fun decisions(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi): SettingsPage {
    val targets = SettingsDecisionsModel.selectedTargets(snapshot, ui.scope)
    val nothingPaired = snapshot.environments.isEmpty()
    val scopeHint = SettingsDecisionsModel.scopeHint(snapshot, ui.scope)

    if (targets.isEmpty()) {
        return if (nothingPaired) {
            page(
                route = SettingsRoute.DECISION_INBOX,
                sections = listOf(
                    section(
                        SettingsControl.Action(
                            id = SettingsControlIds.PAIR_MACHINE,
                            label = SettingsDecisionsModel.PAIR_MACHINE_LABEL,
                            effect = SettingsActionEffect.External(SettingsControlIds.PAIR_MACHINE),
                        ),
                    ),
                ),
                emptyTitle = SettingsDecisionsModel.EMPTY_UNPAIRED,
            )
        } else {
            page(
                route = SettingsRoute.DECISION_INBOX,
                sections = emptyList(),
                emptyTitle = SettingsDecisionsModel.EMPTY_DISCONNECTED,
                emptyDetail = scopeHint,
            )
        }
    }

    val includeClosed = ui.showAnsweredDecisions
    val toggleLabel = if (includeClosed) {
        SettingsDecisionsModel.SHOW_OPEN_ONLY
    } else {
        SettingsDecisionsModel.SHOW_ANSWERED_AND_EXPIRED
    }

    val targetIds = targets.map { it.id }.toSet()
    val firstTargetId = targets.first().id
    val visible = snapshot.decisions.filter { item ->
        val matchesState = includeClosed || item.state == SettingsDecisionState.OPEN
        val matchesEnv = item.environmentId == null || item.environmentId in targetIds
        matchesState && matchesEnv
    }

    val sections = buildList {
        add(
            section(
                SettingsControl.Action(
                    id = SettingsControlIds.DECISIONS_SHOW_ANSWERED,
                    label = toggleLabel,
                    effect = SettingsActionEffect.Mutate,
                ),
                SettingsControl.Action(
                    id = SettingsControlIds.DECISIONS_REFRESH,
                    label = SettingsDecisionsModel.REFRESH,
                    effect = SettingsActionEffect.Mutate,
                ),
                title = scopeHint,
                footer = SettingsDecisionsModel.INTRO_COPY,
            ),
        )
        targets.forEach { target ->
            val envItems = visible.filter { item ->
                (item.environmentId ?: firstTargetId) == target.id
            }
            if (envItems.isNotEmpty()) {
                val rows = envItems.map { item ->
                    SettingsControl.Info(
                        id = "decision." + item.id,
                        label = item.title,
                        value = SettingsDecisionsModel.statusLabel(item.state),
                        subtitle = SettingsDecisionsModel.rowSubtitle(item),
                        labelIsName = true,
                        quoted = item.context?.takeIf { it.isNotBlank() },
                    )
                }
                add(section(*rows.toTypedArray(), title = target.label))
            }
        }
    }

    val emptyTitle = when {
        visible.isNotEmpty() -> null
        includeClosed -> SettingsDecisionsModel.EMPTY_ALL_TITLE
        else -> SettingsDecisionsModel.EMPTY_OPEN_TITLE
    }
    val emptyDetail = when {
        visible.isNotEmpty() -> null
        includeClosed -> SettingsDecisionsModel.EMPTY_ALL_DETAIL
        else -> SettingsDecisionsModel.EMPTY_OPEN_DETAIL
    }

    return page(
        route = SettingsRoute.DECISION_INBOX,
        sections = sections,
        emptyTitle = emptyTitle,
        emptyDetail = emptyDetail,
    )
}
