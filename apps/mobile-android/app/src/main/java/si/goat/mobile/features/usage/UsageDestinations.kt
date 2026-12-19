package si.goat.mobile.features.usage

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.newtask.startNewTask
import si.goat.mobile.core.UsageLimitWindowKind
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Registers RN `SettingsUsage` (`Stack.tsx:506`) and `SettingsUsageAccount` (`Stack.tsx:486`)
 * on lane A1's navigator. Called via one line in `WorkspaceDestinations.kt`.
 */
internal fun GoatDestinationRegistry.registerUsageDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.SettingsUsage) { route ->
        val navigator = LocalGoatNavigator.current
        val tabParam = (route as? GoatRoute.SettingsPage)?.params?.get("tab")
        UsageScreen(
            coreClient = coreClient,
            initialTabParam = tabParam,
            onNavigateBack = { navigator.goBack() },
            onOpenAccount = { accountKey, windowId, windowKind, environmentIds ->
                val params = buildMap {
                    put("accountKey", accountKey)
                    if (windowId != null) put("windowId", windowId)
                    if (windowKind != null) put("windowKind", windowKind.wireName)
                    if (environmentIds != null) put("environmentIds", environmentIds.joinToString(","))
                }
                val accountRoute = GoatRoute.settingsPageRoute(
                    GoatRouteName.SettingsUsageAccount,
                    GoatRouteParams(params),
                )
                if (accountRoute != null) {
                    navigator.navigate(accountRoute)
                }
            },
            onOpenConnections = {
                if (navigator.canOpen(GoatRouteName.SettingsEnvironments)) {
                    GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments)
                        ?.let(navigator::openSettings)
                } else if (navigator.canOpen(GoatRouteName.Connections)) {
                    navigator.navigate(GoatRoute.Connections)
                }
            },
            onOpenThread = { environmentId, threadId ->
                navigator.navigate(
                    GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId))),
                )
            },
            onNewThread = {
                // Lane A9 hook (lane A13 owns this file): RN useAdaptiveWorkspaceLayout().startNewTask (UsageFleetSection.tsx:60,66)
                // opens the draft in a chosen project or Choose project, never an empty draft (pass 6 N7-202).
                navigator.startNewTask(coreClient.newTaskCatalog.value)
            },
        )
    }
    register(GoatRouteName.SettingsUsageAccount) { route ->
        val navigator = LocalGoatNavigator.current
        val params = (route as? GoatRoute.SettingsPage)?.params ?: GoatRouteParams.None
        val accountKey = params["accountKey"].orEmpty()
        val windowId = params["windowId"]?.takeIf { it.isNotBlank() }
        val windowKind = params["windowKind"]?.let { wire ->
            UsageLimitWindowKind.entries.firstOrNull { it.wireName == wire }
        }
        val environmentIds = params["environmentIds"]?.let { raw ->
            if (raw.isBlank()) emptySet() else raw.split(',').filter { it.isNotBlank() }.toSet()
        }
        UsageAccountScreen(
            coreClient = coreClient,
            accountKey = accountKey,
            windowId = windowId,
            windowKind = windowKind,
            environmentIds = environmentIds,
            onNavigateBack = { navigator.goBack() },
        )
    }
}
