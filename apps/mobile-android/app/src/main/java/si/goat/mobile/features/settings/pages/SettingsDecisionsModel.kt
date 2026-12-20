package si.goat.mobile.features.settings.pages

import java.util.Locale
import si.goat.mobile.features.settings.SettingsDecisionItem
import si.goat.mobile.features.settings.SettingsDecisionState
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsScopeFilter
import si.goat.mobile.features.settings.SettingsSuiteSnapshot

/**
 * Decision inbox presentation and filtering (RN apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:24-245).
 */
object SettingsDecisionsModel {
    const val INTRO_COPY = "Decisions your agents asked for. Answer open decisions in the Inbox tab."
    const val SHOW_ANSWERED_AND_EXPIRED = "Show answered and expired"
    const val SHOW_OPEN_ONLY = "Show open only"
    const val REFRESH = "Refresh"
    const val PAIR_MACHINE_LABEL = "Pair a machine"
    const val EMPTY_UNPAIRED = "Pair a machine to see the decisions its agents ask for."
    const val EMPTY_DISCONNECTED = "Decisions show here when a paired machine is connected."
    const val EMPTY_OPEN_TITLE = "No open decisions."
    const val EMPTY_OPEN_DETAIL = "When an agent needs a choice or approval, it appears here and in the Inbox tab."
    const val EMPTY_ALL_TITLE = "No decisions yet."
    const val EMPTY_ALL_DETAIL = "Decisions requested by agents on this machine will appear here."
    const val LOAD_ERROR = "Could not load decisions. Try Refresh."

    /** RN SettingsDecisionInboxRouteScreen.tsx:24-35. */
    fun statusLabel(state: SettingsDecisionState): String = when (state) {
        SettingsDecisionState.OPEN -> "Open"
        SettingsDecisionState.ANSWERED -> "Answered"
        SettingsDecisionState.EXPIRED -> "Expired"
        SettingsDecisionState.WITHDRAWN -> "Withdrawn"
    }

    /** RN SettingsDecisionInboxRouteScreen.tsx:37-59. */
    fun profileLabel(profile: String): String = when (profile.trim().lowercase(Locale.ROOT)) {
        "owner" -> "Owner"
        "worker" -> "Worker"
        "operator" -> "Operator"
        "reviewer" -> "Reviewer"
        "admin" -> "Admin"
        "member" -> "Member"
        "maintainer" -> "Maintainer"
        "readonly", "read-only" -> "Read-only"
        else -> "Answer as: $profile"
    }

    /** Connected environments inside the active settings scope (RN SettingsDecisionInboxRouteScreen.tsx:63). */
    fun selectedTargets(snapshot: SettingsSuiteSnapshot, scope: SettingsScope): List<SettingsEnvironment> {
        val selectedIds = scope.selectedEnvironmentIds
        return snapshot.environments.filter { env ->
            env.connected && (selectedIds == null || env.id in selectedIds)
        }
    }

    /** Scope summary shown above the decision controls (SettingsScopeFilter). */
    fun scopeHint(snapshot: SettingsSuiteSnapshot, scope: SettingsScope): String =
        SettingsScopeFilter.environmentsActionTitle(
            scope.selectedEnvironmentIds?.size,
            snapshot.environments.size,
        )

    /** Multiline row metadata matching RN SettingsDecisionInboxRouteScreen.tsx:188-235. */
    fun rowSubtitle(item: SettingsDecisionItem): String {
        val metaParts = buildList {
            add(statusLabel(item.state))
            if (item.roleLabel.isNotBlank()) add(profileLabel(item.roleLabel))
            if (item.humanRequired) add("Human response required")
            item.hostLabel?.takeIf { it.isNotBlank() }?.let(::add)
        }
        val lines = buildList {
            item.context?.takeIf { it.isNotBlank() }?.let(::add)
            if (metaParts.isNotEmpty()) add(metaParts.joinToString(" · "))
            item.answer?.takeIf { it.isNotBlank() }?.let { answer ->
                val by = item.answeredBy?.takeIf { it.isNotBlank() }?.let { " · $it" } ?: ""
                add("Answered: $answer$by")
            }
            item.expiresLabel?.takeIf { it.isNotBlank() }?.let { add("Expires $it") }
        }
        return lines.joinToString("\n")
    }
}
