package si.goat.mobile.features.liveview

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.CropFree
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Primary Live View surface pairing fail-closed privacy curtain protection, control lease management,
 * tabular FPS/drop telemetry, clamped touch/scroll input, and redacted keystroke dispatch.
 */
@Composable
fun LiveViewScreen(
    client: LiveViewClient,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val viewModel = remember(client) { LiveViewViewModel(client = client) }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val colors = GoatTheme.colors

    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is LiveViewLoadState.Idle) {
            viewModel.load()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        LiveViewHeaderBar(
            session = state.selectedSession,
            onBack = onBack,
            onRefresh = { scope.launch { viewModel.load() } },
        )

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)

        val feedback = state.feedback
        if (feedback != null) {
            Box(modifier = Modifier.padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 8.dp)) {
                GoatFeedbackBanner(
                    message = feedback.message,
                    isWarning = feedback.tone == LiveViewActionFeedback.Tone.WARNING,
                    isDanger = feedback.tone == LiveViewActionFeedback.Tone.DANGER,
                )
            }
        }

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            when (val loadState = state.loadState) {
                LiveViewLoadState.Idle, LiveViewLoadState.Loading -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        GoatStateCard(
                            icon = Icons.Rounded.CropFree,
                            headline = "Connecting Live View",
                            detail = "Negotiating fail-closed privacy curtain and host telemetry.",
                            isLoading = true,
                        )
                    }
                }

                is LiveViewLoadState.Offline -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        GoatStateCard(
                            icon = Icons.Rounded.WifiOff,
                            headline = "Live View offline",
                            detail = loadState.reason,
                            primaryLabel = "Retry",
                            onPrimaryClick = { scope.launch { viewModel.load() } },
                        )
                    }
                }

                is LiveViewLoadState.Failed -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(24.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        GoatStateCard(
                            icon = Icons.Rounded.ErrorOutline,
                            headline = "Live View unavailable",
                            detail = loadState.message,
                            primaryLabel = "Retry",
                            onPrimaryClick = { scope.launch { viewModel.load() } },
                        )
                    }
                }

                LiveViewLoadState.Loaded -> {
                    val session = state.selectedSession
                    if (session != null) {
                        var nowMs by remember(session.sessionId, session.controlLease) {
                            mutableLongStateOf(System.currentTimeMillis())
                        }
                        LaunchedEffect(session.sessionId, session.controlLease) {
                            while (
                                session.controlLease.holder == ControlLeaseHolder.LOCAL_OPERATOR &&
                                session.controlLease.isActive(nowMs)
                            ) {
                                delay(1_000L)
                                nowMs = System.currentTimeMillis()
                            }
                        }
                        val hasLocalLease = state.hasActiveLocalControlLease(nowMs)
                        val remainingSeconds = state.leaseRemainingSeconds(nowMs)
                        val isCurtainVisible = state.isCurtainOverlayVisible

                        Column(
                            modifier = Modifier
                                .fillMaxSize()
                                .verticalScroll(rememberScrollState())
                                .padding(GoatTokens.HeaderEdgePadding),
                            verticalArrangement = Arrangement.spacedBy(14.dp),
                        ) {
                            if (state.sessions.size > 1) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .horizontalScroll(rememberScrollState()),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    state.sessions.forEach { candidate ->
                                        GoatFilterPill(
                                            label = candidate.targetKind.label,
                                            selected = candidate.sessionId == session.sessionId,
                                            onClick = { viewModel.selectSession(candidate.sessionId) },
                                        )
                                    }
                                }
                            }

                            LiveViewTelemetryStrip(telemetry = session.telemetry)

                            LiveViewViewportSurface(
                                session = session,
                                isCurtainVisible = isCurtainVisible,
                                curtainReason = state.activeCurtainReason,
                                hasLocalLease = hasLocalLease,
                                onTap = { x, y ->
                                    scope.launch { viewModel.dispatchTap(x, y) }
                                },
                                onScroll = { x, y, dx, dy ->
                                    scope.launch { viewModel.dispatchScroll(x, y, dx, dy) }
                                },
                                onHistoryNavigate = { back ->
                                    scope.launch { viewModel.navigateHistory(back) }
                                },
                            )

                            LiveViewControlBar(
                                session = session,
                                isCurtainVisible = isCurtainVisible,
                                hasLocalLease = hasLocalLease,
                                remainingSeconds = remainingSeconds,
                                onTakeControl = { scope.launch { viewModel.takeControl() } },
                                onReleaseControl = { scope.launch { viewModel.releaseControl() } },
                                onEmergencyStop = { scope.launch { viewModel.emergencyStop() } },
                            )

                            LiveViewRedactedKeystrokeDock(
                                secureText = state.pendingSecureText,
                                keystrokeState = state.keystrokeState,
                                isEnabled = hasLocalLease && !isCurtainVisible,
                                onSecureTextChange = viewModel::updatePendingSecureText,
                                onSendText = { scope.launch { viewModel.sendRedactedTextInput() } },
                                onSendKey = { key ->
                                    scope.launch { viewModel.sendRedactedKeyPress(key, down = true) }
                                },
                            )
                        }
                    } else {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(24.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            GoatStateCard(
                                icon = Icons.Rounded.CropFree,
                                headline = "No active live view sessions",
                                detail = "Start a browser, desktop, or phone live stream on a connected GOAT host.",
                                primaryLabel = "Refresh",
                                onPrimaryClick = { scope.launch { viewModel.load() } },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LiveViewHeaderBar(
    session: LiveViewSession?,
    onBack: (() -> Unit)?,
    onRefresh: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.HeaderRowHeight)
            .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (onBack != null) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.ChevronLeft,
                    contentDescription = "Back",
                    tint = colors.foreground,
                )
            }
        }

        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = "Live View",
                style = MaterialTheme.typography.headlineSmall,
                color = colors.foreground,
            )
            if (session != null) {
                Text(
                    text = "${session.targetKind.label} · ${session.status.label}",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
            }
        }

        IconButton(
            onClick = onRefresh,
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Surface(
                shape = CircleShape,
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.size(36.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = Icons.Rounded.Refresh,
                        contentDescription = "Refresh live sessions",
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
    }
}
