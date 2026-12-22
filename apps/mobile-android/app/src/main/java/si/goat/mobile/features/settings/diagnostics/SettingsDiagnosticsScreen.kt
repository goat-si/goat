package si.goat.mobile.features.settings.diagnostics

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Diagnostics screen showing startup/fatal crash logs, live thread stream diagnostics, and
 * clipboard report actions (RN features/diagnostics/SettingsDiagnosticsRouteScreen.tsx:117-178,
 * ThreadStreamsSection.tsx:35-59).
 */
@Composable
fun SettingsDiagnosticsScreen(
    crashes: SettingsCrashLogSource?,
    streams: SettingsStreamDiagnosticsSource?,
    version: String,
    build: String,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val vm: SettingsDiagnosticsViewModel = viewModel(
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                SettingsDiagnosticsViewModel(crashes, streams, version, build) as T
        },
    )
    SettingsDiagnosticsScreen(viewModel = vm, actions = actions, modifier = modifier)
}

@Composable
fun SettingsDiagnosticsScreen(
    viewModel: SettingsDiagnosticsViewModel,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val haptics = LocalHapticFeedback.current
    LaunchedEffect(viewModel) { viewModel.load() }

    Column(
        modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.HeaderRowHeight)
                .padding(end = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = actions.back) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = localizedSettingsText("Back"), tint = colors.foreground)
            }
            Text(
                text = localizedSettingsText(SettingsDiagnosticsCopy.TITLE),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(24.dp),
        ) {
            item {
                DiagnosticsSection(title = localizedSettingsText(SettingsDiagnosticsCopy.CRASHES_SECTION)) {
                    when (val crash = state.crashState) {
                        SettingsDiagnosticsCrashState.Loading -> DiagnosticsStatusBlock(
                            icon = null,
                            title = localizedSettingsText(SettingsDiagnosticsCopy.READING_CRASH_LOG),
                            detail = null,
                            loading = true,
                        )
                        SettingsDiagnosticsCrashState.Unavailable -> DiagnosticsStatusBlock(
                            icon = Icons.Outlined.WarningAmber,
                            title = localizedSettingsText(SettingsDiagnosticsCopy.CRASH_LOG_UNAVAILABLE_TITLE),
                            detail = localizedSettingsText(SettingsDiagnosticsCopy.CRASH_LOG_UNAVAILABLE_DETAIL),
                            loading = false,
                        )
                        is SettingsDiagnosticsCrashState.Empty -> DiagnosticsStatusBlock(
                            icon = Icons.Outlined.CheckCircle,
                            title = localizedSettingsText(SettingsDiagnosticsCopy.NO_CRASHES_TITLE),
                            detail = localizedSettingsText(crash.detail),
                            loading = false,
                        )
                        is SettingsDiagnosticsCrashState.Records -> {
                            crash.records.forEachIndexed { index, record ->
                                if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                                CrashRecordRow(record = record)
                            }
                        }
                    }
                }
            }

            if (state.showsThreadStreams) item {
                val streamTitle = localizedSettingsText(SettingsDiagnosticsCopy.THREAD_STREAMS_SECTION).let { base ->
                    if (state.streamCount > 0) "$base (${state.streamCount})" else base
                }
                DiagnosticsSection(title = streamTitle) {
                    if (state.streamLines.isEmpty()) {
                        Text(
                            text = localizedSettingsText(SettingsDiagnosticsCopy.THREAD_STREAMS_EMPTY),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(16.dp),
                        )
                    } else {
                        state.streamLines.forEachIndexed { index, line ->
                            if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                            SelectionContainer {
                                Text(
                                    text = line,
                                    style = GoatTokens.MonoStyle,
                                    color = colors.foreground,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(16.dp),
                                )
                            }
                        }
                    }
                }
            }

            item {
                DiagnosticsSection(
                    title = localizedSettingsText(SettingsDiagnosticsCopy.ACTIONS_SECTION),
                    footer = localizedSettingsText(SettingsDiagnosticsCopy.FOOTER),
                ) {
                    DiagnosticsActionRow(
                        icon = if (state.crashCopied) Icons.Outlined.Check else Icons.Outlined.ContentCopy,
                        label = localizedSettingsText(state.copyCrashLabel),
                        enabled = state.canCopyCrashReport,
                        onClick = {
                            if (viewModel.copyCrashReport { text ->
                                runCatching { clipboard.setText(AnnotatedString(text)) }.isSuccess
                            }) {
                                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            }
                        },
                    )
                    if (state.showsThreadStreams) {
                        DiagnosticsActionRow(
                            icon = if (state.streamCopied) Icons.Outlined.Check else Icons.Outlined.ContentCopy,
                            label = localizedSettingsText(state.copyStreamLabel),
                            enabled = state.canCopyStreamReport,
                            onClick = {
                                if (viewModel.copyStreamReport { text ->
                                    runCatching { clipboard.setText(AnnotatedString(text)) }.isSuccess
                                }) {
                                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                }
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun DiagnosticsSection(
    title: String,
    footer: String? = null,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Surface(
            color = colors.card,
            shape = RoundedCornerShape(GoatRadius.InsetSection),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column { content() }
        }
        footer?.let {
            Text(
                text = it,
                style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 8.dp),
            )
        }
    }
}

@Composable
private fun DiagnosticsStatusBlock(
    icon: ImageVector?,
    title: String,
    detail: String?,
    loading: Boolean,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 32.dp, vertical = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (loading) {
            CircularProgressIndicator(
                color = colors.foreground,
                strokeWidth = 2.dp,
                modifier = Modifier.size(24.dp),
            )
        } else if (icon != null) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(24.dp),
            )
        }
        Text(
            text = title,
            style = if (loading) {
                MaterialTheme.typography.bodyMedium
            } else {
                MaterialTheme.typography.headlineSmall.copy(fontSize = 20.sp, fontWeight = FontWeight.SemiBold)
            },
            color = if (loading) colors.foregroundMuted else colors.foreground,
            textAlign = TextAlign.Center,
        )
        detail?.let {
            Text(
                text = it,
                style = MaterialTheme.typography.bodyLarge.copy(fontSize = 15.sp),
                color = colors.foregroundMuted,
                textAlign = TextAlign.Center,
            )
        }
    }
}

/** The titles the app writes itself. Any other description comes from the system and stays as it is. */
private val CRASH_KIND_LABELS = SettingsExitKind.entries.map { it.label } + listOf("Uncaught exception", "Low memory kill")

@Composable
private fun CrashRecordRow(record: SettingsCrashRecord) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = record.timestampLabel,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
        SelectionContainer {
            Text(
                text = if (record.description in CRASH_KIND_LABELS) localizedSettingsText(record.description) else record.description,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.danger,
            )
        }
        if (record.frames.isNotEmpty()) {
            SelectionContainer {
                Text(
                    text = record.frames.take(4).joinToString("\n"),
                    style = GoatTokens.MonoStyle,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
private fun DiagnosticsActionRow(
    icon: ImageVector,
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .alpha(if (enabled) 1f else 0.45f)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = colors.foreground,
            modifier = Modifier.size(22.dp),
        )
        Spacer(Modifier.width(12.dp))
        Text(
            text = label,
            style = MaterialTheme.typography.bodyLarge,
            color = colors.foreground,
            modifier = Modifier.weight(1f),
        )
    }
}
