package si.goat.mobile.features.settings

import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskControlIds
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRoutes
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsPage

/** Where a Settings control leads. Registration maps each target to a navigator route or an external handler. */
sealed interface SettingsTarget {
    /** A Settings page; Memory pages carry the host they manage (RN SettingsRouteScreen.tsx:327-332). */
    data class Page(val route: SettingsRoute, val environmentId: String? = null) : SettingsTarget
    data object Diagnostics : SettingsTarget
    /**
     * The pairing page (SettingsEnvironmentNew) with what it is for: RN passes `intent` from every entry point
     * (`hub`, `change-hub` with `replaceEnvironmentId`, `add-server`) and `routeFor` for a new route to one machine
     * (SettingsEnvironmentsRouteScreen.tsx:112-118,271; SettingsEnvironmentDetailRouteScreen.tsx:368).
     */
    data class PairMachine(
        val intent: ConnectHubIntent? = null,
        val replaceEnvironmentId: String? = null,
        val routeFor: String? = null,
    ) : SettingsTarget
    data class EnvironmentDetail(val environmentId: String) : SettingsTarget
    /** The 1Password accounts of one machine. */
    data class SecretProviders(val environmentId: String) : SettingsTarget
    data class License(val entryKey: String) : SettingsTarget
    data object Legal : SettingsTarget
    data class Url(val url: String) : SettingsTarget
    data object ScheduledTaskNew : SettingsTarget
    data class CreateTaskOn(val environmentId: String) : SettingsTarget
    data class ScheduledTaskEdit(val taskId: String, val environmentId: String? = null) : SettingsTarget
    data object ScheduledTaskBranch : SettingsTarget
    data object ScheduledTaskModel : SettingsTarget
    /** Opens the top-level Inbox tab directly from Settings (e.g. Agent approvals waiting banner). */
    data object Inbox : SettingsTarget
    /** A thread by its own id on [environmentId], such as the last run of a routine. */
    data class Thread(val environmentId: String, val threadId: String) : SettingsTarget
}

/**
 * How the Settings screens open other screens. Built from the navigator at registration: [canOpen] is false
 * for a target whose screen is not registered, and screens do not compose a control for such a target (rule c).
 */
class SettingsActions(
    val canOpen: (SettingsTarget) -> Boolean,
    val open: (SettingsTarget) -> Unit,
    val back: () -> Unit,
    /** Leaves the page of a machine that was just removed. */
    val machineRemoved: () -> Unit = back,
)

/** The page control effects that leave the page, as targets. */
fun SettingsActionEffect.External.target(): SettingsTarget? = when {
    key == SettingsControlIds.ABOUT_DIAGNOSTICS -> SettingsTarget.Diagnostics
    key == SettingsControlIds.PAIR_MACHINE -> SettingsTarget.PairMachine(ConnectHubIntent.HUB)
    key == ScheduledTaskControlIds.NEW_TASK -> SettingsTarget.ScheduledTaskNew
    key.startsWith(ScheduledTaskControlIds.EDIT_TASK_PREFIX) ->
        SettingsTarget.ScheduledTaskEdit(key.removePrefix(ScheduledTaskControlIds.EDIT_TASK_PREFIX))
    key.startsWith("url:") -> SettingsTarget.Url(key.removePrefix("url:"))
    else -> null
}

/** The RN route name of each Settings page (Stack.tsx:288-516, goat-settings-screens.ts:52-97). */
object SettingsSuiteRoutes {
    const val ENVIRONMENT_ID = "environmentId"

    fun nameOf(route: SettingsRoute): GoatRouteName = when (route) {
        SettingsRoute.ACCOUNT -> GoatRouteName.SettingsAccount
        SettingsRoute.ACCOUNT_DELETE -> GoatRouteName.SettingsAccountDelete
        SettingsRoute.HUB_DEVICES -> GoatRouteName.SettingsHubNodes
        SettingsRoute.PAIRED_HOSTS -> GoatRouteName.SettingsEnvironments
        SettingsRoute.NOTIFICATIONS -> GoatRouteName.SettingsNotifications
        SettingsRoute.APPEARANCE -> GoatRouteName.SettingsAppearance
        SettingsRoute.KEYBOARD -> GoatRouteName.SettingsKeyboard
        SettingsRoute.LANGUAGE -> GoatRouteName.SettingsLanguage
        SettingsRoute.NAVIGATION_TABS -> GoatRouteName.SettingsNavigation
        SettingsRoute.MICROPHONE -> GoatRouteName.SettingsMicrophone
        SettingsRoute.GOAT_BOT -> GoatRouteName.SettingsGoatBot
        SettingsRoute.CHANNELS -> GoatRouteName.SettingsChannels
        SettingsRoute.CONNECTORS -> GoatRouteName.SettingsConnectors
        SettingsRoute.AGENT_APPROVALS -> GoatRouteName.SettingsAgentApprovals
        SettingsRoute.DECISION_INBOX -> GoatRouteName.SettingsDecisionInbox
        SettingsRoute.SCHEDULED_TASKS -> GoatRouteName.SettingsScheduledTasks
        SettingsRoute.PROJECT_OVERVIEW -> GoatRouteName.SettingsProjectOverview
        // The hub row links SettingsOrganization; SettingsProjectGrouping is the link alias (Stack.tsx:384-394).
        SettingsRoute.PROJECT_GROUPING -> GoatRouteName.SettingsOrganization
        SettingsRoute.THREAD_BEHAVIOR -> GoatRouteName.SettingsThreads
        SettingsRoute.FOLLOW_UPS -> GoatRouteName.SettingsFollowUp
        SettingsRoute.ARCHIVED_THREADS -> GoatRouteName.SettingsArchive
        SettingsRoute.MEMORY -> GoatRouteName.SettingsMemory
        SettingsRoute.PROVIDER_ACCOUNTS -> GoatRouteName.SettingsProviderAccounts
        SettingsRoute.NEW_THREADS -> GoatRouteName.SettingsEnvironmentNewThreads
        SettingsRoute.SOURCE_CONTROL -> GoatRouteName.SettingsEnvironmentSourceControl
        SettingsRoute.AGENT_BEHAVIOR -> GoatRouteName.SettingsEnvironmentAgentBehavior
        SettingsRoute.MAINTENANCE -> GoatRouteName.SettingsEnvironmentMaintenance
        SettingsRoute.ABOUT -> GoatRouteName.SettingsAbout
        SettingsRoute.CLIENT_STORAGE -> GoatRouteName.SettingsClientStorage
        SettingsRoute.OPEN_SOURCE_LICENSES -> GoatRouteName.SettingsOpenSourceLicenses
        SettingsRoute.LEGAL -> GoatRouteName.SettingsLegal
    }

    /** The page a route name draws; SettingsProjectGrouping draws the grouping page too. */
    fun routeOf(name: GoatRouteName): SettingsRoute? =
        if (name == GoatRouteName.SettingsProjectGrouping) SettingsRoute.PROJECT_GROUPING
        else SettingsRoute.entries.firstOrNull { nameOf(it) == name }

    /** The navigator route for a target, or null when the target is not a route (external URL). */
    fun goatRoute(target: SettingsTarget): GoatRoute? = when (target) {
        is SettingsTarget.Page -> if (target.route == SettingsRoute.LEGAL) {
            GoatRoute.SettingsLegal
        } else {
            val params = target.environmentId?.let { GoatRouteParams(mapOf(ENVIRONMENT_ID to it)) } ?: GoatRouteParams.None
            GoatRoute.settingsPageRoute(nameOf(target.route), params)
        }
        SettingsTarget.Diagnostics -> GoatRoute.settingsPageRoute(GoatRouteName.SettingsDiagnostics)
        is SettingsTarget.PairMachine -> GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew, pairingParams(target))
        is SettingsTarget.EnvironmentDetail -> GoatRoute.SettingsEnvironmentDetail(target.environmentId)
        is SettingsTarget.SecretProviders -> GoatRoute.settingsPageRoute(
            GoatRouteName.SettingsSecretProviders, GoatRouteParams(mapOf(ENVIRONMENT_ID to target.environmentId)),
        )
        is SettingsTarget.License -> GoatRoute.SettingsOpenSourceLicense(target.entryKey)
        SettingsTarget.Legal -> GoatRoute.SettingsLegal
        is SettingsTarget.Url -> null
        SettingsTarget.Inbox -> null
        is SettingsTarget.CreateTaskOn -> GoatRoute.settingsPageRoute(
            GoatRouteName.SettingsScheduledTaskNew, GoatRouteParams(mapOf(ENVIRONMENT_ID to target.environmentId)),
        )
        SettingsTarget.ScheduledTaskNew -> ScheduledTaskRoutes.newTaskRoute()
        is SettingsTarget.ScheduledTaskEdit -> ScheduledTaskRoutes.editTaskRoute(target.taskId, target.environmentId)
        SettingsTarget.ScheduledTaskBranch -> ScheduledTaskRoutes.branchPickerRoute()
        SettingsTarget.ScheduledTaskModel -> ScheduledTaskRoutes.modelPickerRoute()
        is SettingsTarget.Thread -> GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(target.environmentId, target.threadId)))
    }

    private fun pairingParams(target: SettingsTarget.PairMachine): GoatRouteParams {
        val values = buildMap {
            target.intent?.let { put("intent", it.wire) }
            target.replaceEnvironmentId?.let { put("replaceEnvironmentId", it) }
            target.routeFor?.let { put("routeFor", it) }
        }
        return if (values.isEmpty()) GoatRouteParams.None else GoatRouteParams(values)
    }

    /** The host a Memory page manages, read from its route params. */
    fun environmentIdOf(route: GoatRoute): String? = (route as? GoatRoute.SettingsPage)?.params?.get(ENVIRONMENT_ID)
}

