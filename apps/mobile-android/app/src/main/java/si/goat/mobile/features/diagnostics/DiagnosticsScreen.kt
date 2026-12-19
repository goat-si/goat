package si.goat.mobile.features.diagnostics

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.HealthAndSafety
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipboardManager
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.settings.BindM4CCallbackSlot
import si.goat.mobile.features.settings.rememberM4CRetainedViewModel
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private const val CLIPBOARD_SLOT = "diagnostics:clipboard"
private const val EXPORT_READY_SLOT = "diagnostics:onExportReady"

@Composable
fun DiagnosticsScreen(
    service: DiagnosticsService,
    onNavigateBack: (() -> Unit)? = null,
    onExportReady: ((RedactedDiagnosticsExport) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val handle = rememberM4CRetainedViewModel(
        storeKey = "m4c:diagnostics",
        serviceKey = service,
    ) { scope, holder ->
        val clipboardSlot = holder.slot<ClipboardManager>(CLIPBOARD_SLOT)
        DiagnosticsViewModel(
            service = service,
            scope = scope,
            copyToClipboard = { text ->
                val activeClipboard = clipboardSlot.get()
                    ?: throw IllegalStateException("Clipboard is unavailable while screen is detached.")
                activeClipboard.setText(AnnotatedString(text))
            },
        )
    }
    BindM4CCallbackSlot(holder = handle.holder, slotName = CLIPBOARD_SLOT, value = clipboard)
    BindM4CCallbackSlot(holder = handle.holder, slotName = EXPORT_READY_SLOT, value = onExportReady)
    val viewModel = handle.viewModel
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.loadState is DiagnosticsLoadState.Idle) {
            viewModel.load()
        }
    }

    state.pendingConfirmation?.let { pending ->
        AlertDialog(
            onDismissRequest = viewModel::cancelConfirmation,
            title = { Text(pending.title, color = colors.foreground) },
            text = { Text(pending.message, color = colors.foregroundMuted) },
            containerColor = colors.card,
            confirmButton = {
                TextButton(
                    onClick = viewModel::confirmClearVolatileCache,
                    enabled = !state.isPerformingAction,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(pending.confirmButtonTitle, color = colors.danger)
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelConfirmation,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Cancel", color = colors.foreground)
                }
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onNavigateBack != null) {
                IconButton(onClick = onNavigateBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
                }
            }
            Text(
                text = "Diagnostics",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .semantics { heading() },
            )
            IconButton(
                onClick = { viewModel.load() },
                enabled = !state.isPerformingAction,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    Icons.Rounded.Refresh,
                    contentDescription = "Refresh diagnostics",
                    tint = if (state.isPerformingAction) colors.foregroundMuted else colors.foreground,
                )
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val load = state.loadState) {
            is DiagnosticsLoadState.Idle, is DiagnosticsLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.HealthAndSafety,
                    headline = "Collecting redacted diagnostics",
                    detail = "Inspecting runtime health, route latency, and cache storage.",
                    isLoading = true,
                )
            }
            is DiagnosticsLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Could not load diagnostics",
                    detail = load.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = { viewModel.load() },
                )
            }
            is DiagnosticsLoadState.Loaded -> {
                val snapshot = load.snapshot
                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    if (snapshot.isOffline) {
                        item(key = "offline", contentType = "banner") {
                            GoatFeedbackBanner(
                                message = "Offline — diagnostics reflect local device health and cached telemetry.",
                                isWarning = true,
                            )
                        }
                    }
                    state.actionErrorMessage?.let { err ->
                        item(key = "error", contentType = "banner") { GoatFeedbackBanner(message = err, isDanger = true) }
                    } ?: state.statusBannerMessage?.let { msg ->
                        item(key = "banner", contentType = "banner") { GoatFeedbackBanner(message = msg) }
                    }
                    item(key = "runtime", contentType = "runtime") {
                        DiagnosticsRuntimeCard(snapshot = snapshot)
                    }
                    item(key = "cache", contentType = "cache") {
                        DiagnosticsCacheHealthCard(
                            storage = snapshot.storage,
                            isBusy = state.isPerformingAction,
                            onRequestClearCache = viewModel::requestClearVolatileCacheConfirmation,
                        )
                    }
                    item(key = "export", contentType = "export") {
                        DiagnosticsExportCard(
                            logs = snapshot.recentLogs,
                            lastExport = state.lastExportedBundle,
                            isBusy = state.isPerformingAction,
                            onCopyBundle = viewModel::copyRedactedBundle,
                            onExportBundle = {
                                val exportSlot = handle.holder?.slot<(RedactedDiagnosticsExport) -> Unit>(EXPORT_READY_SLOT)
                                viewModel.exportRedactedBundle { bundle ->
                                    exportSlot?.get()?.invoke(bundle)
                                }
                            },
                        )
                    }
                }
            }
        }
    }
}
