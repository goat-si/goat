package si.goat.mobile.ui.workspace

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.bots.BotsTabState
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.features.library.DEFAULT_NAVIGABLE_LIBRARY_SECTIONS
import si.goat.mobile.ui.features.library.LibraryScreen
import si.goat.mobile.ui.features.threads.ThreadsScreen

@Composable
internal fun WorkspaceHeaderBanners(
    cutoverState: CutoverMigrationState?,
    workspaceNotice: String?,
    onRetryCutover: () -> Unit,
    onDismissNotice: () -> Unit,
) {
    Column(
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when (cutoverState) {
            is CutoverMigrationState.Incomplete -> GoatFeedbackBanner(
                message = "Cutover migration incomplete (${cutoverState.report.failures.size} key(s) pending).",
                isWarning = true,
                actionLabel = "Retry",
                onAction = onRetryCutover,
            )
            is CutoverMigrationState.Failed -> GoatFeedbackBanner(
                message = "Cutover migration failed (${cutoverState.errorCategory}).",
                isDanger = true,
                actionLabel = "Retry",
                onAction = onRetryCutover,
            )
            else -> Unit
        }
        if (workspaceNotice != null) {
            GoatFeedbackBanner(
                message = workspaceNotice,
                isWarning = true,
                onDismiss = onDismissNotice,
            )
        }
    }
}

@Composable
internal fun TabContentHost(
    selectedTab: WorkspaceTab,
    coreClient: GoatCoreClient,
    tabViewModels: WorkspaceTabViewModels,
    botsState: BotsTabState,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
) {
    when (selectedTab) {
        WorkspaceTab.BOTS -> BotsScreen(
            coreClient = coreClient,
            state = botsState,
            onOpenPairing = onOpenPairing,
            onManageMachines = {},
        )

        WorkspaceTab.THREADS -> ThreadsScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.threads,
        )

        WorkspaceTab.INBOX -> InboxScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.inbox,
        )

        WorkspaceTab.LIBRARY -> LibraryScreen(
            coreClient = coreClient,
            cutoverStateFlow = cutoverStateFlow,
            onRetryCutover = onRetryCutover,
            onOpenPairing = onOpenPairing,
            isPreviewDemoActive = isPreviewDemoActive,
            onTogglePreviewDemo = onTogglePreviewDemo,
            onSelectSectionCallback = onSelectLibrarySection,
            navigableSections = DEFAULT_NAVIGABLE_LIBRARY_SECTIONS,
            viewModel = tabViewModels.library,
        )
    }
}
