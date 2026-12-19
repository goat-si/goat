package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.core.GoatCoreClient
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
        PullRequestsRouteScreen(coreClient = coreClient)
    }
    register(GoatRouteName.PullRequestFilterSearch) { route ->
        PullRequestFilterSearchScreen(
            route = route as GoatRoute.PullRequestFilterSearch,
            coreClient = coreClient,
        )
    }
}
