package si.goat.mobile.features.pullrequests

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.activity.registerPullRequestActivityDestinations
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.detail.registerPullRequestDetailDestinations
import si.goat.mobile.features.pullrequests.files.registerPullRequestFileDestinations
import si.goat.mobile.features.pullrequests.list.registerPullRequestListDestinations
import si.goat.mobile.features.pullrequests.sheets.registerPullRequestSheetDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/**
 * Registers the pull request routes (RN Stack.tsx:713-813 and the ThreadPullRequests sheet, Stack.tsx:1022-1029).
 * WorkspaceDestinations calls this with one line. A null [reviewDrafts] uses the process-wide store saved on this
 * device (PullRequestReviewDraftHolder); tests pass their own.
 */
internal fun GoatDestinationRegistry.registerPullRequestDestinations(
    coreClient: GoatCoreClient,
    draftStore: ThreadDraftStore,
    reviewDrafts: PullRequestReviewDraftStore? = null,
) {
    registerPullRequestListDestinations(coreClient)
    registerPullRequestDetailDestinations(coreClient, draftStore, reviewDrafts)
    registerPullRequestActivityDestinations(coreClient)
    registerPullRequestSheetDestinations(coreClient, reviewDrafts)
    registerPullRequestFileDestinations(coreClient, reviewDrafts)
}
