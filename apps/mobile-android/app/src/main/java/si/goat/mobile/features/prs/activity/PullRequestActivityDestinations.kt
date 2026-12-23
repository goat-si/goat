package si.goat.mobile.features.prs.activity

import si.goat.mobile.features.prs.ui.ProvideForgeLinks
import si.goat.mobile.core.models.GoatCoreClient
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
        val params = (route as GoatRoute.PullRequestDiscussion).params
        ProvideForgeLinks(coreClient, params["environmentId"].orEmpty(), params["projectId"].orEmpty()) {
            PullRequestDiscussionRoute(route = route, coreClient = coreClient)
        }
    }
    register(GoatRouteName.PullRequestGuideStop) { route ->
        val params = (route as GoatRoute.PullRequestGuideStop).params
        ProvideForgeLinks(coreClient, params["environmentId"].orEmpty(), params["projectId"].orEmpty()) {
            PullRequestGuideStopRoute(route = route, coreClient = coreClient)
        }
    }
}
