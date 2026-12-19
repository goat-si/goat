package si.goat.mobile.features.reviewdecisions

import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Registers Wave 12G review and decision destinations on [GoatDestinationRegistry].
 *
 * - `SettingsDecisionInbox` -> [DecisionHistoryScreen]
 *   (RN: apps/mobile/src/features/settings/goat-settings-screens.ts:93,
 *   apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:61-117).
 * - `Decisions` -> [LiveDecisionsScreen]
 *   (RN: apps/mobile/src/Stack.tsx:708,
 *   apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx:44-304).
 */
internal fun GoatDestinationRegistry.registerReviewDecisionsDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.SettingsDecisionInbox) {
        val navigator = LocalGoatNavigator.current
        val context = LocalContext.current
        val repository = remember(coreClient) { CoreReviewDecisionsRepository(coreClient) }
        val attachmentReleaser = remember(context) { AppOwnedReviewAttachmentReleaser(context) }
        val owner = LocalViewModelStoreOwner.current
        val viewModel: ReviewAndDecisionsViewModel = if (owner != null) {
            val factory = remember(repository, attachmentReleaser) {
                object : ViewModelProvider.Factory {
                    @Suppress("UNCHECKED_CAST")
                    override fun <T : ViewModel> create(modelClass: Class<T>): T =
                        ReviewAndDecisionsViewModel(
                            repository = repository,
                            attachmentReleaser = attachmentReleaser,
                        ) as T
                }
            }
            viewModel(
                viewModelStoreOwner = owner,
                key = "wave12g_decision_history_${System.identityHashCode(coreClient)}",
                factory = factory,
            )
        } else {
            remember(repository, attachmentReleaser) {
                ReviewAndDecisionsViewModel(
                    repository = repository,
                    attachmentReleaser = attachmentReleaser,
                )
            }
        }
        LaunchedEffect(viewModel, repository) {
            repository.loadEnvironments().onSuccess { environments ->
                viewModel.setHistoryEnvironments(environments)
            }
            repository.loadProjects().onSuccess { projects ->
                viewModel.setHistoryProjects(projects)
            }
        }
        val pairRoute = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironmentNew)
        val canPair = pairRoute != null && navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)
        DecisionHistoryScreen(
            viewModel = viewModel,
            onBack = { navigator.goBack() },
            onPairMachine = if (canPair) {
                { navigator.navigate(pairRoute!!) }
            } else {
                null
            },
        )
    }

    register(GoatRouteName.Decisions) {
        val navigator = LocalGoatNavigator.current
        val repository = remember(coreClient) { CoreReviewDecisionsRepository(coreClient) }
        val owner = LocalViewModelStoreOwner.current
        val viewModel: LiveDecisionsViewModel = if (owner != null) {
            val factory = remember(repository) {
                object : ViewModelProvider.Factory {
                    @Suppress("UNCHECKED_CAST")
                    override fun <T : ViewModel> create(modelClass: Class<T>): T =
                        LiveDecisionsViewModel(repository) as T
                }
            }
            viewModel(
                viewModelStoreOwner = owner,
                key = "wave12g_live_decisions_${System.identityHashCode(coreClient)}",
                factory = factory,
            )
        } else {
            remember(repository) { LiveDecisionsViewModel(repository) }
        }
        val historyRoute = GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox)
        val canOpenHistory = historyRoute != null && navigator.canOpen(GoatRouteName.SettingsDecisionInbox)
        val canOpenThread = navigator.canOpen(GoatRouteName.Thread)
        LiveDecisionsScreen(
            viewModel = viewModel,
            onBack = { navigator.goBack() },
            onOpenDecisionHistory = if (canOpenHistory) {
                { navigator.navigate(historyRoute!!) }
            } else {
                null
            },
            onOpenThread = if (canOpenThread) {
                { environmentId, threadId ->
                    navigator.selectDetail(
                        GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId))),
                    )
                }
            } else {
                null
            },
        )
    }
}
