package si.goat.mobile.features.pullrequests.files

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.sheets.rememberPullRequestReviewDrafts
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.thread.ThreadPullRequestsSheet
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/**
 * Registers the pull request files, file diff, and thread-linked pull requests destinations.
 *
 * Routes:
 * - [GoatRouteName.PullRequestFiles] (form sheet 0.6, Stack.tsx:733-742)
 * - [GoatRouteName.PullRequestFile] (card, Stack.tsx:729-732)
 * - [GoatRouteName.ThreadPullRequests] (form sheet 0.55, Stack.tsx:1022-1029)
 */
internal fun GoatDestinationRegistry.registerPullRequestFileDestinations(
    coreClient: GoatCoreClient,
    drafts: PullRequestReviewDraftStore? = null,
) {
    register(GoatRouteName.PullRequestFiles) { route ->
        val params = (route as GoatRoute.PullRequestFiles).params
        val target = PullRequestTarget.from(params) ?: return@register
        PullRequestFilesSheet(
            target = target,
            commit = PullRequestRoutes.commit(params),
            coreClient = coreClient,
        )
    }
    register(GoatRouteName.PullRequestFile) { route ->
        val params = (route as GoatRoute.PullRequestFile).params
        val target = PullRequestTarget.from(params) ?: return@register
        PullRequestFileDiffScreen(
            target = target,
            path = PullRequestRoutes.path(params).orEmpty(),
            commit = PullRequestRoutes.commit(params),
            focusLine = PullRequestRoutes.line(params),
            replacingDraftId = PullRequestRoutes.draftId(params),
            coreClient = coreClient,
            drafts = drafts ?: rememberPullRequestReviewDrafts(),
        )
    }
    register(GoatRouteName.ThreadPullRequests) { route ->
        val ref = (route as GoatRoute.ThreadPullRequests).ref
        ThreadPullRequestsSheet(
            ref = ref,
            coreClient = coreClient,
        )
    }
}
