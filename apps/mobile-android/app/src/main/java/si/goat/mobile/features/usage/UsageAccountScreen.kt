package si.goat.mobile.features.usage

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import java.time.ZoneId
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal sealed interface UsageAccountDisplayState {
    data object Loading : UsageAccountDisplayState
    data class NotAttached(val message: String) : UsageAccountDisplayState
    data class Error(val message: String) : UsageAccountDisplayState
    data object MissingAccount : UsageAccountDisplayState
    data class Ready(val detail: ResolvedUsageAccountDetail) : UsageAccountDisplayState
}

internal fun resolveUsageAccountDisplayState(
    detail: ResolvedUsageAccountDetail?,
    isLoading: Boolean,
    isNotAttached: Boolean,
    errorMessage: String?,
): UsageAccountDisplayState = when {
    isLoading -> UsageAccountDisplayState.Loading
    detail != null -> UsageAccountDisplayState.Ready(detail)
    isNotAttached -> UsageAccountDisplayState.NotAttached(
        errorMessage?.takeIf { it.isNotBlank() } ?: GoatCoreClient.USAGE_NOT_ATTACHED_REASON,
    )
    !errorMessage.isNullOrBlank() -> UsageAccountDisplayState.Error(errorMessage)
    else -> UsageAccountDisplayState.MissingAccount
}

@Composable
fun UsageAccountScreen(
    coreClient: GoatCoreClient,
    accountKey: String,
    windowId: String?,
    windowKind: UsageLimitWindowKind?,
    environmentIds: Set<String>?,
    onNavigateBack: () -> Unit,
    clock: () -> Long = { System.currentTimeMillis() },
    zoneId: ZoneId = ZoneId.systemDefault(),
    modifier: Modifier = Modifier,
) {
    val vmKey = remember(accountKey, environmentIds) {
        "usage-account:$accountKey:${environmentIds?.sorted()?.joinToString(",") ?: "all"}"
    }
    val factory = remember(coreClient, clock, zoneId) {
        UsageViewModel.Factory(coreClient, UsageTab.LIMITS.paramValue, clock, zoneId, autoLoad = true)
    }
    val usageViewModel: UsageViewModel = viewModel(key = vmKey, factory = factory)
    val state by usageViewModel.uiState.collectAsStateWithLifecycle()

    val detail = remember(state.environments, environmentIds, accountKey, windowId, windowKind) {
        findAccountDetail(deduplicateLimitGroups(state.environments, environmentIds), accountKey, windowId, windowKind)
    }

    UsageAccountContent(
        detail = detail,
        nowEpochMs = state.nowEpochMs,
        zoneId = zoneId,
        isLoading = state.isLoading && state.snapshot == null,
        isNotAttached = state.isNotAttached,
        errorMessage = state.errorMessage,
        isResetting = detail != null && state.resettingAccountKey == detail.account.key,
        resetFeedback = state.resetCreditFeedback,
        resetFeedbackIsError = state.resetCreditIsError,
        onNavigateBack = onNavigateBack,
        onRetry = { usageViewModel.load(refresh = false) },
        onRedeemCredit = { creditId ->
            val account = detail?.account ?: return@UsageAccountContent
            usageViewModel.redeemResetCredit(account.environmentId, account.accountId, account.key, creditId)
        },
        modifier = modifier,
    )
}

@Composable
fun UsageAccountContent(
    detail: ResolvedUsageAccountDetail?,
    nowEpochMs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
    isLoading: Boolean = false,
    isNotAttached: Boolean = false,
    errorMessage: String? = null,
    isResetting: Boolean = false,
    resetFeedback: String? = null,
    resetFeedbackIsError: Boolean = false,
    onNavigateBack: () -> Unit,
    onRetry: (() -> Unit)? = null,
    onRedeemCredit: (creditId: String?) -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var emailRevealed by rememberSaveable(detail?.account?.key) { mutableStateOf(false) }
    var pendingCreditOption by remember { mutableStateOf<UsageResetCreditOption?>(null) }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().height(GoatTokens.HeaderRowHeight).padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onNavigateBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = stringResource(R.string.action_back), tint = colors.foreground)
            }
            Text(
                text = stringResource(R.string.settings_account),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp).semantics { heading() },
            )
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val displayState = resolveUsageAccountDisplayState(detail, isLoading, isNotAttached, errorMessage)) {
            UsageAccountDisplayState.Loading -> UsageCenteredMessage("Loading account…", Modifier.fillMaxSize())
            is UsageAccountDisplayState.NotAttached -> UsageCenteredMessage(
                message = displayState.message,
                modifier = Modifier.fillMaxSize(),
            )
            is UsageAccountDisplayState.Error -> UsageCenteredMessage(
                message = displayState.message,
                actionLabel = if (onRetry != null) stringResource(R.string.action_retry) else null,
                onAction = onRetry,
                modifier = Modifier.fillMaxSize(),
            )
            UsageAccountDisplayState.MissingAccount -> UsageCenteredMessage(
                message = "This account is no longer reporting limits on the selected environments.",
                modifier = Modifier.fillMaxSize(),
            )
            is UsageAccountDisplayState.Ready -> {
                val account = displayState.detail.account
                val selectedWindow = displayState.detail.selectedWindow
                LazyColumn(
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                ) {
                    item(key = "account-identity") {
                        AccountIdentityCard(account, emailRevealed) { emailRevealed = !emailRevealed }
                    }
                    if (selectedWindow != null) {
                        item(key = "account-window") {
                            AccountWindowCard(account, selectedWindow, nowEpochMs, zoneId)
                        }
                    }
                    item(key = "account-source") { AccountSourceCard(account) }
                    val credits = account.resetCredits
                    if (credits != null) {
                        item(key = "account-reset-credits") {
                            AccountResetCreditsCard(
                                credits = credits,
                                nowEpochMs = nowEpochMs,
                                isResetting = isResetting,
                                resetFeedback = resetFeedback,
                                resetFeedbackIsError = resetFeedbackIsError,
                                onRequestRedeem = { pendingCreditOption = it },
                            )
                        }
                    }
                }
            }
        }
    }

    val confirmOption = pendingCreditOption
    if (confirmOption != null) {
        AlertDialog(
            onDismissRequest = { pendingCreditOption = null },
            containerColor = colors.card,
            title = { Text("Use a reset credit?", style = MaterialTheme.typography.titleLarge, color = colors.foreground) },
            text = { Text(confirmOption.confirmDescription, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
            dismissButton = {
                TextButton(
                    onClick = { pendingCreditOption = null },
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(stringResource(R.string.action_cancel), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        val id = confirmOption.creditId.takeIf { it.isNotBlank() }
                        pendingCreditOption = null
                        onRedeemCredit(id)
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Use credit", style = MaterialTheme.typography.labelLarge)
                }
            },
        )
    }
}

@Composable
private fun AccountIdentityCard(
    account: UsageLimitAccount,
    emailRevealed: Boolean,
    onToggleRevealEmail: () -> Unit,
) {
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                GoatProviderGlyph(provider = account.provider.id, size = 24.dp, tint = colors.foreground)
                Text(
                    text = account.displayName.ifBlank { account.provider.label },
                    style = MaterialTheme.typography.headlineSmall.copy(fontWeight = FontWeight.Bold),
                    color = colors.foreground,
                )
            }
            account.email?.trim()?.takeIf { it.isNotEmpty() }?.let { rawEmail ->
                val a11yLabel = if (emailRevealed) "Hide account email" else "Reveal account email"
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = a11yLabel }
                        .clickable(role = Role.Button, onClick = onToggleRevealEmail),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = if (emailRevealed) rawEmail else UsageFormatting.maskAccountEmail(rawEmail),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            account.plan?.trim()?.takeIf { it.isNotEmpty() }?.let {
                Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
            if (account.zeroSpendCap) {
                Text("Monthly spend: $0 cap", style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
            }
        }
    }
}

@Composable
private fun AccountWindowCard(
    account: UsageLimitAccount,
    window: UsageLimitWindow,
    nowEpochMs: Long,
    zoneId: ZoneId,
) {
    val colors = GoatTheme.colors
    val evenPace = evenPaceRemainingPercent(window, nowEpochMs)

    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(window.label, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                text = "${window.remainingPercent}% left",
                style = MaterialTheme.typography.headlineSmall.copy(
                    fontSize = 28.sp,
                    lineHeight = 34.sp,
                    fontWeight = FontWeight.Bold,
                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                ),
                color = colors.foreground,
            )
            UsageQuotaBar(window.remainingPercent, usageProviderInk(account.provider, colors), evenPace)
            window.resetsAtEpochMs?.let { resetsAt ->
                Text(
                    text = stringResource(R.string.usage_resets_time, UsageFormatting.formatResetDateTime(resetsAt, zoneId)),
                    style = MaterialTheme.typography.bodyMedium.tabular(),
                    color = colors.foregroundMuted,
                )
            }
            if (evenPace != null) {
                Text("Even pace: $evenPace% left by now", style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
            }
            val restores = window.restoresPercent
            if (restores != null && restores > 0) {
                Text("Restores $restores% of the pool", style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
            }
        }
    }
}

@Composable
private fun AccountSourceCard(account: UsageLimitAccount) {
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(
                text = if (account.environmentLabels.isNotEmpty()) {
                    stringResource(R.string.a8_media_status_signed_in)
                } else {
                    stringResource(R.string.files_mode_source)
                },
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
            if (account.environmentLabels.isNotEmpty()) {
                for (label in account.environmentLabels) {
                    Text(label, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                }
            } else {
                Text(
                    text = account.sourceLabel.ifBlank { account.provider.label },
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

@Composable
private fun AccountResetCreditsCard(
    credits: UsageResetCredits,
    nowEpochMs: Long,
    isResetting: Boolean,
    resetFeedback: String?,
    resetFeedbackIsError: Boolean,
    onRequestRedeem: (UsageResetCreditOption) -> Unit,
) {
    val colors = GoatTheme.colors
    val summaryText = if (credits.bankedCount > 0) {
        val noun = if (credits.bankedCount == 1) "reset credit" else "reset credits"
        val expiry = credits.nextExpiresAtEpochMs?.let { " · next expires in ${UsageFormatting.formatDuration(it - nowEpochMs)}" }.orEmpty()
        "${UsageFormatting.formatCount(credits.bankedCount)} $noun banked$expiry"
    } else {
        "No reset credits banked"
    }
    val options = when {
        credits.options.isNotEmpty() -> credits.options
        credits.bankedCount > 0 -> listOf(
            UsageResetCreditOption(
                creditId = "",
                label = "Reset window",
                remainingCount = credits.bankedCount,
                expiresAtEpochMs = credits.nextExpiresAtEpochMs,
                confirmDescription = "Redeeming a reset credit clears your current rate-limit window.",
            ),
        )
        else -> emptyList()
    }

    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Reset credits", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(summaryText, style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
            credits.unsupportedReason?.takeIf { it.isNotBlank() }?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            for (option in options) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(option.label, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                        val detail = buildList {
                            add("${UsageFormatting.formatCount(option.remainingCount)} available")
                            option.expiresAtEpochMs?.let { add("expires in ${UsageFormatting.formatDuration(it - nowEpochMs)}") }
                        }.joinToString(" · ")
                        Text(detail, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted)
                    }
                    Button(
                        onClick = { onRequestRedeem(option) },
                        enabled = !isResetting && credits.canManageProviders && option.remainingCount > 0,
                        colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(if (isResetting) "Using…" else "Use reset", style = MaterialTheme.typography.labelLarge)
                    }
                }
            }
            if (!credits.canManageProviders) {
                Text("This connection cannot manage provider accounts.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            if (!resetFeedback.isNullOrBlank()) {
                Surface(
                    color = if (resetFeedbackIsError) colors.dangerSurface else colors.statusOnlineSurface,
                    border = BorderStroke(GoatTokens.BorderWidth, if (resetFeedbackIsError) colors.dangerBorder else colors.border),
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = resetFeedback,
                        style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                        color = if (resetFeedbackIsError) colors.danger else colors.statusOnline,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    )
                }
            }
        }
    }
}
