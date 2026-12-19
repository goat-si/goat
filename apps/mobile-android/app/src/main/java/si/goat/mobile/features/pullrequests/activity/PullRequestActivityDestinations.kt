package si.goat.mobile.features.pullrequests.activity

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/**
 * Registers the PR Discussion and PR Guide Stop routes.
 *
 * Ports RN Stack.tsx:725-728 (PullRequestGuideStop) and Stack.tsx:782-785 (PullRequestDiscussion).
 */
internal fun GoatDestinationRegistry.registerPullRequestActivityDestinations(
    coreClient: GoatCoreClient,
) {
    register(GoatRouteName.PullRequestDiscussion) { route ->
        PullRequestDiscussionRoute(
            route = route as GoatRoute.PullRequestDiscussion,
            coreClient = coreClient,
        )
    }
    register(GoatRouteName.PullRequestGuideStop) { route ->
        PullRequestGuideStopRoute(
            route = route as GoatRoute.PullRequestGuideStop,
            coreClient = coreClient,
        )
    }
}
