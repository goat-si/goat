package si.goat.mobile.ui.features.library

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun LibraryScreen(
    coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    onOpenPairing: () -> Unit,
    isPreviewDemoActive: Boolean = false,
    onTogglePreviewDemo: (() -> Unit)? = null,
    selectedSectionOverride: LibrarySectionId? = null,
    onSelectSectionCallback: ((LibrarySectionId?) -> Unit)? = null,
    navigableSections: Set<LibrarySectionId> = DEFAULT_NAVIGABLE_LIBRARY_SECTIONS,
    viewModel: LibraryViewModel? = null,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalLibraryViewModel(
        coreClient = coreClient,
        cutoverStateFlow = cutoverStateFlow,
        onRetryCutover = onRetryCutover,
        isPreviewDemoActive = isPreviewDemoActive,
    )
    LaunchedEffect(activeViewModel, isPreviewDemoActive) {
        activeViewModel.setPreviewDemoActive(isPreviewDemoActive)
    }
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val effectiveSelectedSection = if (onSelectSectionCallback != null) {
        selectedSectionOverride
    } else {
        state.selectedSection
    }

    if (state.confirmClearCacheVisible) {
        ConfirmClearCacheDialog(
            onConfirm = activeViewModel::confirmClearVolatileCache,
            onDismiss = activeViewModel::dismissClearVolatileCache,
        )
    }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (state.feedbackMessage != null) {
            item(key = "library-feedback", contentType = "feedback") {
                GoatFeedbackBanner(
                    message = state.feedbackMessage.orEmpty(),
                    onDismiss = activeViewModel::dismissFeedback,
                )
            }
        }

        if (state.connectionState is CoreConnectionState.Unbound) {
            item(key = "library-unbound-notice", contentType = "notice") {
                Surface(
                    onClick = onOpenPairing,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = "Unbound core runtime",
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = (state.connectionState as CoreConnectionState.Unbound).reason,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }

        item(key = "header-library", contentType = "section-header") {
            LibrarySectionHeader("Workspace library")
        }

        items(
            items = state.librarySections,
            key = { section -> "library:${section.id.name}" },
            contentType = { "library-section" },
        ) { section ->
            val isNavigable = onSelectSectionCallback != null && section.id in navigableSections
            LibrarySectionCard(
                section = section,
                selected = isNavigable && section.id == effectiveSelectedSection,
                navigable = isNavigable,
                onClick = if (isNavigable) {
                    { onSelectSectionCallback?.invoke(section.id) }
                } else {
                    null
                },
            )
        }

        item(key = "header-machines", contentType = "section-header") {
            LibrarySectionHeader("Connected machines")
        }
        item(key = "card-machines", contentType = "machines-card") {
            ConnectedMachinesCard(
                hosts = state.hosts,
                onSwitchHost = activeViewModel::switchHost,
                onDisconnectHost = activeViewModel::disconnectHost,
                onRemoveHost = activeViewModel::removeHost,
                onOpenPairing = onOpenPairing,
            )
        }

        item(key = "header-privacy", contentType = "section-header") {
            LibrarySectionHeader("Notifications")
        }
        item(key = "card-privacy", contentType = "privacy-card") {
            NotificationPrivacyCard(
                selectedMode = state.preferences.notificationPrivacy,
                onSelectMode = activeViewModel::setNotificationPrivacy,
            )
        }

        item(key = "header-appearance", contentType = "section-header") {
            LibrarySectionHeader("Appearance")
        }
        item(key = "card-appearance", contentType = "appearance-card") {
            AppearanceCard(
                themeMode = state.preferences.themeMode,
                dynamicColorEnabled = state.preferences.dynamicColorEnabled,
                onSelectTheme = activeViewModel::setThemeMode,
                onToggleDynamicColor = activeViewModel::setDynamicColor,
            )
        }

        item(key = "header-diagnostics", contentType = "section-header") {
            LibrarySectionHeader("Storage & diagnostics")
        }
        item(key = "card-diagnostics", contentType = "diagnostics-card") {
            StorageAndDiagnosticsCard(
                state = state,
                onRequestClearCache = activeViewModel::requestClearVolatileCache,
                onRetryCutover = activeViewModel::retryCutover,
                onTogglePreviewDemo = onTogglePreviewDemo,
            )
        }
    }
}

internal val DEFAULT_NAVIGABLE_LIBRARY_SECTIONS: Set<LibrarySectionId> = setOf(
    LibrarySectionId.PULL_REQUESTS,
    LibrarySectionId.ARCHIVE,
)

@Composable
private fun rememberLocalLibraryViewModel(
    coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
): LibraryViewModel {
    val latestRetryCutover by rememberUpdatedState(onRetryCutover)
    val vmScope = remember(coreClient, cutoverStateFlow) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    return remember(coreClient, cutoverStateFlow, vmScope) {
        LibraryViewModel(
            coreClient = coreClient,
            cutoverStateFlow = cutoverStateFlow,
            onRetryCutover = { latestRetryCutover() },
            isPreviewDemoActive = isPreviewDemoActive,
            scope = vmScope,
        )
    }
}
