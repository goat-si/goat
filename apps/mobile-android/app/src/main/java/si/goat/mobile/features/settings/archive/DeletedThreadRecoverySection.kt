package si.goat.mobile.features.settings.archive

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.settings.localizedSettingsText

@Composable
private fun rememberArchiveKorean(): Boolean {
    val config = LocalConfiguration.current
    val locale = if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    return GoatTokens.isKoreanLocale(locale) || GoatTokens.isKoreanLocale(Locale.getDefault())
}

/**
 * 7-day "Recently deleted" thread recovery shelf mounted inside [SettingsArchiveScreen]
 * (`U-P0-12`, mirroring Web `ArchivedThreadsPage.tsx` `V1SoftDeletedThreadsShelf`).
 * Follows Recessed Precision (`INV-01..10`, `PHIL-01..07`, `UX-STATE-01`): 100% opaque surface,
 * neutral monochrome Restore CTA, destructive permanent delete gated behind an explicit EN/KO dialog.
 */
@Composable
internal fun DeletedThreadRecoverySection(
    state: DeletedThreadRecoveryUiState,
    onRetry: () -> Unit,
    onRestore: (receiptId: String) -> Unit,
    onPurge: (receiptId: String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val ko = rememberArchiveKorean()
    var confirmPurgeReceipt by remember { mutableStateOf<DeletedThreadReceipt?>(null) }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = if (ko) "최근 삭제된 스레드 (7일 복구)" else localizedSettingsText("Recently deleted (7-day recovery)"),
                style = MaterialTheme.typography.titleMedium,
                fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = if (ko) {
                    "삭제한 스레드는 최대 7일 동안 여기서 복원하거나 영구 삭제할 수 있습니다."
                } else {
                    localizedSettingsText("Deleted threads stay recoverable here for up to 7 days before permanent removal.")
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }

        if (state.unreadMachines.isNotEmpty()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = stringResource(R.string.b22_deleted_load_failed_on, state.unreadMachines.joinToString(", ")),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = onRetry) { Text(stringResource(R.string.settings_suite_retry), color = colors.foreground) }
            }
        }

        if (state.statusMessage != null) {
            Text(
                text = localizedSettingsText(state.statusMessage),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }

        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.SheetRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                when {
                    state.isLoading && state.receipts.isEmpty() -> {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(16.dp),
                                strokeWidth = 2.dp,
                                color = colors.foreground,
                            )
                            Text(
                                text = if (ko) "삭제된 스레드 불러오는 중…" else localizedSettingsText("Loading recently deleted threads…"),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }

                    state.errorMessage != null && state.receipts.isEmpty() -> {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(
                                text = localizedSettingsText(state.errorMessage),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.danger,
                            )
                            AutomationPillButton(
                                label = if (ko) "다시 시도" else localizedSettingsText("Retry"),
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                onClick = onRetry,
                            )
                        }
                    }

                    state.receipts.isEmpty() -> {
                        Text(
                            text = if (ko) {
                                "최근 7일 내 복구 가능한 삭제 스레드가 없습니다."
                            } else {
                                localizedSettingsText("No recoverable deleted threads from the last 7 days.")
                            },
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }

                    else -> {
                        if (state.errorMessage != null) {
                            Text(
                                text = localizedSettingsText(state.errorMessage),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.danger,
                            )
                        }
                        state.receipts.forEachIndexed { index, receipt ->
                            if (index > 0) {
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            }
                            DeletedThreadReceiptRow(
                                receipt = receipt,
                                pendingOp = state.pendingOp,
                                ko = ko,
                                onRestore = { onRestore(receipt.receiptId) },
                                onRequestPurge = { confirmPurgeReceipt = receipt },
                            )
                        }
                    }
                }
            }
        }
    }

    confirmPurgeReceipt?.let { target ->
        val displayTitle = target.title ?: target.threadId
        AlertDialog(
            onDismissRequest = { confirmPurgeReceipt = null },
            containerColor = colors.card,
            tonalElevation = 0.dp,
            titleContentColor = colors.foreground,
            textContentColor = colors.foregroundMuted,
            title = {
                Text(
                    text = if (ko) "영구 삭제할까요?" else localizedSettingsText("Delete permanently?"),
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = GoatTokens.emphasisWeight(FontWeight.SemiBold),
                )
            },
            text = {
                Text(
                    text = if (ko) {
                        "\"$displayTitle\" 스레드의 복구 데이터를 영구 삭제합니다. 이 작업은 되돌릴 수 없습니다."
                    } else {
                        localizedSettingsText("Permanently delete recovery data for \"$displayTitle\"? This cannot be undone.")
                    },
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val id = target.receiptId
                        confirmPurgeReceipt = null
                        onPurge(id)
                    },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (ko) "영구 삭제" else localizedSettingsText("Delete permanently"),
                        color = colors.danger,
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            },
            dismissButton = {
                TextButton(
                    onClick = { confirmPurgeReceipt = null },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (ko) "취소" else localizedSettingsText("Cancel"),
                        color = colors.foreground,
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DeletedThreadReceiptRow(
    receipt: DeletedThreadReceipt,
    pendingOp: PendingReceiptOp?,
    ko: Boolean,
    onRestore: () -> Unit,
    onRequestPurge: () -> Unit,
) {
    val colors = GoatTheme.colors
    val busy = pendingOp != null
    val restoringThis = pendingOp?.receiptId == receipt.receiptId && pendingOp.action == PendingReceiptAction.RESTORE
    val purgingThis = pendingOp?.receiptId == receipt.receiptId && pendingOp.action == PendingReceiptAction.PURGE
    val title = receipt.title ?: if (ko) "제목 없는 스레드" else localizedSettingsText("Untitled thread")
    val daysLeft = receipt.remainingDays()
    val expiryLine = when {
        daysLeft != null ->
            if (ko) "${daysLeft}일 후 영구 삭제"
            else localizedSettingsText(if (daysLeft == 1L) "1 day left" else "$daysLeft days left")
        receipt.expiresAt.isNotBlank() ->
            if (ko) "만료: ${receipt.expiresAt}" else localizedSettingsText("Expires ${receipt.expiresAt}")
        else -> null
    }
    val metaParts = listOfNotNull(receipt.machine, receipt.branch, expiryLine)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (metaParts.isNotEmpty()) {
                Text(
                    text = metaParts.joinToString(" \u00b7 "),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            AutomationPillButton(
                label = when {
                    restoringThis -> if (ko) "복원 중…" else localizedSettingsText("Restoring…")
                    else -> if (ko) "복원" else localizedSettingsText("Restore")
                },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                accessibilityLabel = if (ko) "$title 복원" else localizedSettingsText("Restore $title"),
                enabled = !busy,
                onClick = onRestore,
            )
            AutomationPillButton(
                label = when {
                    purgingThis -> if (ko) "삭제 중…" else localizedSettingsText("Deleting…")
                    else -> if (ko) "영구 삭제" else localizedSettingsText("Delete permanently")
                },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                accessibilityLabel = if (ko) "$title 영구 삭제" else localizedSettingsText("Delete $title permanently"),
                destructive = true,
                enabled = !busy,
                onClick = onRequestPurge,
            )
        }
    }
}
