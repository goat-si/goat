package si.goat.mobile.features.prs

import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.issues.registerIssueDestinations
import si.goat.mobile.features.prs.activity.registerPullRequestActivityDestinations
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.detail.registerPullRequestDetailDestinations
import si.goat.mobile.features.prs.files.registerPullRequestFileDestinations
import si.goat.mobile.features.prs.list.registerPullRequestListDestinations
import si.goat.mobile.features.prs.sheets.registerPullRequestSheetDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/**
 * Registers the pull request routes (RN Stack.tsx:713-813 and the ThreadPullRequests sheet, Stack.tsx:1022-1029), and the Forge Issues
 * routes opened from the pull request list.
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
    registerIssueDestinations(coreClient)
}
