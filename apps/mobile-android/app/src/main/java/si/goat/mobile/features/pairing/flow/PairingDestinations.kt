package si.goat.mobile.features.pairing.flow

import androidx.compose.runtime.Composable
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Lane A5's routes (Stack.tsx): Pair and ConnectionsNew (form sheets) and SettingsEnvironmentNew ("Add
 * Environment") draw RN `ConnectionsNewRouteScreen`; Connections draws RN `ConnectionsRouteScreen`.
 */
internal fun GoatDestinationRegistry.registerPairingDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.Pair) { route -> PairingDestination(coreClient, (route as GoatRoute.Pair).params, isFormSheet = true) }
    register(GoatRouteName.ConnectionsNew) { route ->
        PairingDestination(coreClient, (route as GoatRoute.ConnectionsNew).params, isFormSheet = true)
    }
    register(GoatRouteName.SettingsEnvironmentNew) { route ->
        PairingDestination(coreClient, (route as? GoatRoute.SettingsPage)?.params ?: GoatRouteParams.None, isFormSheet = false)
    }
    register(GoatRouteName.Connections) {
        val navigator = LocalGoatNavigator.current
        ConnectionsRouteScreen(
            host = coreClient.pairingHost,
            onBack = { navigator.goBack() },
            onAddConnection = { navigator.navigate(GoatRoute.ConnectionsNew()) },
        )
    }
}

@Composable
private fun PairingDestination(coreClient: GoatCoreClient, params: GoatRouteParams, isFormSheet: Boolean) {
    val navigator = LocalGoatNavigator.current
    PairingRouteScreen(
        host = coreClient.pairingHost,
        penChannel = coreClient.penChannel,
        params = PairingRouteParams.from(params),
        isFormSheet = isFormSheet,
        onClose = { navigator.goBack() },
    )
}

/**
 * RN `openSettings(navigation, "SettingsEnvironmentNew")`, the "Pair a machine" entry of the tabs and the
 * account menu, and RN `navigate("SettingsEnvironmentNew", { intent })` when the entry names what the pairing is
 * for ("Pair another machine" passes [ConnectHubIntent.ADD_SERVER], SettingsEnvironmentsRouteScreen.tsx:271).
 * The intent travels as the route param `intent` (`"hub"`, `"change-hub"` or `"add-server"`); without it the page
 * chooses from the saved machines (connectHubIntent.ts:6-16). Until a lane registers the Settings list the page
 * opens on its own, so Back returns to the caller instead of the Settings list.
 */
fun GoatNavigator.openAddEnvironment(intent: ConnectHubIntent? = null): Boolean {
    require(intent != ConnectHubIntent.ADD_ROUTE) { "Add route opens from a machine with routeFor, not from an entry point" }
    val params = intent?.let { GoatRouteParams(mapOf("intent" to it.wire)) } ?: GoatRouteParams.None
    val page = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew, params) ?: return false
    return if (canOpen(GoatRouteName.Settings)) openSettings(page) else navigate(page)
}
