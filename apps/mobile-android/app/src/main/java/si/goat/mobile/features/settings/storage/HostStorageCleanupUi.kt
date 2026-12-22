package si.goat.mobile.features.settings.storage

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.threads.WorktreeRemoveTarget

@Composable
private fun rememberStorageKorean(): Boolean {
    val config = LocalConfiguration.current
    val locale = if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    return GoatTokens.isKoreanLocale(locale) || GoatTokens.isKoreanLocale(Locale.getDefault())
}

private fun formatBytes(bytes: Long): String {
    if (bytes < 1024L) return "$bytes B"
    val kb = bytes / 1024.0
    if (kb < 1024.0) return String.format(Locale.US, "%.1f KB", kb)
    val mb = kb / 1024.0
    if (mb < 1024.0) return String.format(Locale.US, "%.1f MB", mb)
    return String.format(Locale.US, "%.2f GB", mb / 1024.0)
}

/**
 * Host Storage Cleanup, Worktree Removal, Clone Cancellation, Dev Import, and Project Folder
 * actions (`U-P0-8` & `U-P1-6`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun HostStorageCleanupUi(
    state: HostStorageCleanupUiState,
    worktrees: List<WorktreeRemovalCandidate> = emptyList(),
    activeClones: List<ActiveProjectCloneItem> = emptyList(),
    devImportAvailable: Boolean = false,
    projectRootPath: String? = null,
    onRunCleanup: (background: Boolean) -> Unit,
    onRemoveWorktree: (target: WorktreeRemoveTarget, force: Boolean, deleteBranch: Boolean) -> Unit,
    onCancelClone: (cloneId: String) -> Unit,
    onImportFromDev: () -> Unit,
    onDismissDevImport: () -> Unit,
    onOpenProjectFolder: (workspaceRoot: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val ko = rememberStorageKorean()
    var confirmRemoveWorktree by remember { mutableStateOf<WorktreeRemovalCandidate?>(null) }
    var confirmCancelClone by remember { mutableStateOf<ActiveProjectCloneItem?>(null) }
    val pillMinTouch = Modifier.heightIn(min = GoatTokens.MinTouchTarget)

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        state.errorMessage?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
        state.statusMessage?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }

        // 1. Host Storage Cleanup
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = if (ko) "호스트 스토리지 정리" else "Storage cleanup",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                state.activeRun?.let { run ->
                    Text(
                        text = if (ko) "실행 #${run.number}: ${run.state}" else "Run #${run.number}: ${run.state}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                state.latestReport?.let { report ->
                    Text(
                        text = if (ko) {
                            "제거 ${report.removedCount} · 유지 ${report.keptCount} · 확보 ${formatBytes(report.bytesFreed)}"
                        } else {
                            "Removed ${report.removedCount} \u00b7 Kept ${report.keptCount} \u00b7 Freed ${formatBytes(report.bytesFreed)}"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    AutomationPillButton(
                        label = if (ko) "지금 정리" else "Run cleanup",
                        modifier = pillMinTouch,
                        primary = true,
                        enabled = !state.busy,
                        onClick = { onRunCleanup(false) },
                    )
                    AutomationPillButton(
                        label = if (ko) "백그라운드 정리" else "Run in background",
                        modifier = pillMinTouch,
                        enabled = !state.busy,
                        onClick = { onRunCleanup(true) },
                    )
                }
            }
        }

        // 2. Worktrees & Active Clones
        if (worktrees.isNotEmpty() || activeClones.isNotEmpty() || !projectRootPath.isNullOrBlank()) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = if (ko) "워크트리 및 프로젝트 도구" else "Worktrees & Project tools",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                        color = colors.foreground,
                        modifier = Modifier.semantics { heading() },
                    )
                    worktrees.forEachIndexed { idx, wt ->
                        if (idx > 0) HorizontalDivider(color = colors.divider)
                        Row(
                            modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Column(Modifier.weight(1f)) {
                                Text(
                                    text = wt.branchLabel,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = wt.path,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            AutomationPillButton(
                                label = if (ko) "제거" else "Remove",
                                modifier = pillMinTouch,
                                destructive = true,
                                enabled = !state.busy,
                                onClick = { confirmRemoveWorktree = wt },
                            )
                        }
                    }
                    activeClones.forEach { clone ->
                        HorizontalDivider(color = colors.divider)
                        Row(
                            modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = if (ko) "복제 중: ${clone.label}" else "Cloning: ${clone.label}",
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foreground,
                                modifier = Modifier.weight(1f),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            AutomationPillButton(
                                label = if (ko) "복제 취소" else "Cancel clone",
                                modifier = pillMinTouch,
                                destructive = true,
                                enabled = !state.busy,
                                onClick = { confirmCancelClone = clone },
                            )
                        }
                    }
                    if (!projectRootPath.isNullOrBlank()) {
                        HorizontalDivider(color = colors.divider)
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = projectRootPath,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            AutomationPillButton(
                                label = if (ko) "폴더 열기" else "Open folder",
                                modifier = pillMinTouch,
                                enabled = !state.busy,
                                onClick = { onOpenProjectFolder(projectRootPath) },
                            )
                        }
                    }
                }
            }
        }

        // 3. GOAT 2 (Dev) Settings Import (U-P1-6)
        if (devImportAvailable && !state.devImportDismissed) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = if (ko) "GOAT 2 (Dev)에서 설정 가져오기" else "Import from GOAT 2 (Dev)",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                        color = colors.foreground,
                        modifier = Modifier.semantics { heading() },
                    )
                    Text(
                        text = if (ko) {
                            "비밀 키를 제외한 설정, 프로바이더 인스턴스, 프로젝트를 안전하게 가져옵니다."
                        } else {
                            "Import non-secret settings, provider instances, and projects from GOAT 2 (Dev)."
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    state.devImportReport?.let { rep ->
                        Text(
                            text = if (ko) {
                                "인스턴스 ${rep.providerInstancesImported}개 · 프로젝트 ${rep.projectsImported}개 가져옴"
                            } else {
                                "Imported ${rep.providerInstancesImported} instances \u00b7 ${rep.projectsImported} projects"
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        AutomationPillButton(
                            label = if (ko) "가져오기" else "Import",
                            modifier = pillMinTouch,
                            primary = true,
                            enabled = !state.busy,
                            onClick = onImportFromDev,
                        )
                        AutomationPillButton(
                            label = if (ko) "닫기" else "Dismiss",
                            modifier = pillMinTouch,
                            enabled = !state.busy,
                            onClick = onDismissDevImport,
                        )
                    }
                }
            }
        }
    }

    confirmRemoveWorktree?.let { target ->
        AlertDialog(
            onDismissRequest = { confirmRemoveWorktree = null },
            containerColor = colors.card,
            tonalElevation = 0.dp,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { Text(if (ko) "워크트리를 제거할까요?" else "Remove worktree?") },
            text = {
                Text(
                    if (ko) "\"${target.branchLabel}\" 워크트리를 호스트에서 제거합니다."
                    else "Remove worktree \"${target.branchLabel}\" from this host?",
                )
            },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = {
                        confirmRemoveWorktree = null
                        val removeTarget = if (!target.threadId.isNullOrBlank()) {
                            WorktreeRemoveTarget.Thread(target.threadId)
                        } else {
                            WorktreeRemoveTarget.Path(target.path)
                        }
                        onRemoveWorktree(removeTarget, false, false)
                    },
                ) { Text(if (ko) "제거" else "Remove", color = colors.danger) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = { confirmRemoveWorktree = null },
                ) { Text(if (ko) "취소" else "Cancel", color = colors.foreground) }
            },
        )
    }

    confirmCancelClone?.let { target ->
        AlertDialog(
            onDismissRequest = { confirmCancelClone = null },
            containerColor = colors.card,
            tonalElevation = 0.dp,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = { Text(if (ko) "프로젝트 복제를 취소할까요?" else "Cancel project clone?") },
            text = {
                Text(
                    if (ko) "\"${target.label}\" 복제 작업을 중단합니다."
                    else "Cancel the active clone for \"${target.label}\"?",
                )
            },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = {
                        confirmCancelClone = null
                        onCancelClone(target.cloneId)
                    },
                ) { Text(if (ko) "복제 취소" else "Cancel clone", color = colors.danger) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = { confirmCancelClone = null },
                ) { Text(if (ko) "계속" else "Keep cloning", color = colors.foreground) }
            },
        )
    }
}
