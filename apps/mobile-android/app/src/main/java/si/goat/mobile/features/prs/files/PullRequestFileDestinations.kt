package si.goat.mobile.features.prs.files

import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModelProvider
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.detail.findComponentActivity
import si.goat.mobile.features.prs.sheets.rememberPullRequestReviewDrafts
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.thread.ThreadPullRequestsSheet
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder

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
        // The shell keeps the unsent thread drafts in the activity; the thread screens read the same store.
        val activity = LocalContext.current.findComponentActivity()
        val threadDrafts = remember(activity, coreClient) {
            activity?.let { ViewModelProvider(it)[WorkspaceTabViewModelsHolder::class.java].draftStore(coreClient) }
        }
        PullRequestFileDiffScreen(
            target = target,
            path = PullRequestRoutes.path(params).orEmpty(),
            commit = PullRequestRoutes.commit(params),
            focusLine = PullRequestRoutes.line(params),
            replacingDraftId = PullRequestRoutes.draftId(params),
            coreClient = coreClient,
            drafts = drafts ?: rememberPullRequestReviewDrafts(),
            threadDrafts = threadDrafts,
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
