package si.goat.mobile.features.pullrequests.sheets

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestEditField
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestReviewMode
import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Registers the five pull request sheet/modal/picker routes (`Stack.tsx:743-813`):
 * - [GoatRouteName.PullRequestReview] (form sheet at 0.75)
 * - [GoatRouteName.PullRequestEdit] (form sheet at 0.75)
 * - [GoatRouteName.PullRequestReviewers] (form sheet at 0.75)
 * - [GoatRouteName.PullRequestLabels] (pushed card on Android)
 * - [GoatRouteName.PullRequestInlineComment] (full-screen modal on Android)
 */
internal fun GoatDestinationRegistry.registerPullRequestSheetDestinations(
    coreClient: GoatCoreClient,
    drafts: PullRequestReviewDraftStore? = null,
) {
    register(GoatRouteName.PullRequestReview) { route ->
        val params = (route as GoatRoute.PullRequestReview).params
        val target = PullRequestTarget.from(params)
        val mode = PullRequestRoutes.reviewMode(params) ?: PullRequestReviewMode.REVIEW
        if (target == null) {
            MissingParamsGoBack()
        } else {
            PullRequestReviewScreen(coreClient = coreClient, drafts = drafts ?: rememberPullRequestReviewDrafts(), target = target, mode = mode)
        }
    }

    register(GoatRouteName.PullRequestEdit) { route ->
        val params = (route as GoatRoute.PullRequestEdit).params
        val target = PullRequestTarget.from(params)
        val field = PullRequestRoutes.editField(params)
        val comment = PullRequestRoutes.editComment(params)
        if (target == null || field == null || (field == PullRequestEditField.COMMENT && comment == null)) {
            MissingParamsGoBack()
        } else {
            PullRequestEditScreen(coreClient = coreClient, target = target, field = field, comment = comment)
        }
    }

    register(GoatRouteName.PullRequestReviewers) { route ->
        val params = (route as GoatRoute.PullRequestReviewers).params
        val target = PullRequestTarget.from(params)
        if (target == null) {
            MissingParamsGoBack()
        } else {
            PullRequestReviewersScreen(coreClient = coreClient, target = target)
        }
    }

    register(GoatRouteName.PullRequestLabels) { route ->
        val params = (route as GoatRoute.PullRequestLabels).params
        val target = PullRequestTarget.from(params)
        if (target == null) {
            MissingParamsGoBack()
        } else {
            PullRequestLabelsScreen(coreClient = coreClient, target = target)
        }
    }

    register(GoatRouteName.PullRequestInlineComment) { route ->
        val params = (route as GoatRoute.PullRequestInlineComment).params
        val target = PullRequestTarget.from(params)
        val path = PullRequestRoutes.path(params)
        val position = PullRequestRoutes.position(params)
        val headSha = PullRequestRoutes.headSha(params)
        val code = PullRequestRoutes.code(params)
        if (target == null || path == null || position == null || headSha == null || code == null) {
            MissingParamsGoBack()
        } else {
            PullRequestInlineCommentScreen(
                coreClient = coreClient,
                drafts = drafts ?: rememberPullRequestReviewDrafts(),
                params = PullRequestInlineCommentArgs(
                    target = target,
                    path = path,
                    oldPath = PullRequestRoutes.oldPath(params),
                    position = position,
                    headSha = headSha,
                    code = code,
                    draftId = PullRequestRoutes.draftId(params),
                ),
            )
        }
    }
}

@Composable
private fun MissingParamsGoBack() {
    val navigator = LocalGoatNavigator.current
    LaunchedEffect(navigator) {
        navigator.goBack()
    }
}
