package si.goat.mobile.ui.features.pairing

import androidx.compose.runtime.Composable
import si.goat.mobile.core.GoatCoreClient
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
    register(GoatRouteName.Pair) { route -> PairingDestination(coreClient, (route as GoatRoute.Pair).params) }
    register(GoatRouteName.ConnectionsNew) { route -> PairingDestination(coreClient, (route as GoatRoute.ConnectionsNew).params) }
    register(GoatRouteName.SettingsEnvironmentNew) { route ->
        PairingDestination(coreClient, (route as? GoatRoute.SettingsPage)?.params ?: GoatRouteParams.None)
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
private fun PairingDestination(coreClient: GoatCoreClient, params: GoatRouteParams) {
    val navigator = LocalGoatNavigator.current
    PairingRouteScreen(
        host = coreClient.pairingHost,
        penChannel = coreClient.penChannel,
        params = PairingRouteParams.from(params),
        onClose = { navigator.goBack() },
    )
}

/**
 * RN `openSettings(navigation, "SettingsEnvironmentNew")`, the "Pair a machine" entry of the tabs and the
 * account menu. Until a lane registers the Settings list the page opens on its own, so Back returns to the
 * caller instead of the Settings list.
 */
fun GoatNavigator.openAddEnvironment(params: GoatRouteParams = GoatRouteParams.None): Boolean {
    val page = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew, params) ?: return false
    return if (canOpen(GoatRouteName.Settings)) openSettings(page) else navigate(page)
}
