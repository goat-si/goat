package si.goat.mobile.features.prs.list

import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/**
 * Registers the PR list and filter-search routes (`Stack.tsx:713-717, 767-783`).
 * Called by `PullRequestDestinations.kt`.
 */
internal fun GoatDestinationRegistry.registerPullRequestListDestinations(
    coreClient: GoatCoreClient,
) {
    register(GoatRouteName.PullRequests) { _ ->
        val context = LocalContext.current
        // Before the screen builds its list holder, which looks the cache up by client.
        remember(coreClient, context) { PullRequestListDiskCache.attach(coreClient, context) }
        PullRequestsRouteScreen(coreClient = coreClient)
    }
    register(GoatRouteName.PullRequestFilterSearch) { route ->
        PullRequestFilterSearchScreen(
            route = route as GoatRoute.PullRequestFilterSearch,
            coreClient = coreClient,
        )
    }
}
