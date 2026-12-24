package si.goat.mobile.features.usage

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshDefaults
import androidx.compose.material3.pulltorefresh.pullToRefresh
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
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
import si.goat.mobile.designsystem.l10n.appCopy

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
        isRefreshing = state.isSummaryRefreshing,
        canPullToRefresh = !state.isNotAttached,
        isNotAttached = state.isNotAttached,
        errorMessage = state.errorMessage,
        isResetting = detail != null && state.resettingAccountKey == detail.account.key,
        resetFeedback = state.resetCreditFeedback,
        resetFeedbackIsError = state.resetCreditIsError,
        onNavigateBack = onNavigateBack,
        onRetry = { usageViewModel.load(refresh = false) },
        onRefresh = {
            if (!state.isSummaryRefreshing) {
                usageViewModel.load(refresh = true)
            }
        },
        onRedeemCredit = { creditId ->
            val account = detail?.account ?: return@UsageAccountContent
            usageViewModel.redeemResetCredit(account.environmentId, account.accountId, account.key, creditId)
        },
        modifier = modifier,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun UsageAccountContent(
    detail: ResolvedUsageAccountDetail?,
    nowEpochMs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
    isLoading: Boolean = false,
    isRefreshing: Boolean = false,
    canPullToRefresh: Boolean = false,
    isNotAttached: Boolean = false,
    errorMessage: String? = null,
    isResetting: Boolean = false,
    resetFeedback: String? = null,
    resetFeedbackIsError: Boolean = false,
    onNavigateBack: () -> Unit,
    onRetry: (() -> Unit)? = null,
    onRefresh: (() -> Unit)? = null,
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

        val pullState = rememberPullToRefreshState()
        val ptrEnabled = canPullToRefresh && onRefresh != null
        when (val displayState = resolveUsageAccountDisplayState(detail, isLoading, isNotAttached, errorMessage)) {
            UsageAccountDisplayState.Loading -> UsageCenteredMessage(stringResource(R.string.usage_account_loading), Modifier.fillMaxSize())
            is UsageAccountDisplayState.NotAttached -> UsageCenteredMessage(
                message = displayState.message,
                modifier = Modifier.fillMaxSize(),
            )
            is UsageAccountDisplayState.Error -> Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .pullToRefresh(
                        isRefreshing = isRefreshing,
                        state = pullState,
                        enabled = ptrEnabled,
                        onRefresh = { onRefresh?.invoke() },
                    ),
            ) {
                Box(modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()), contentAlignment = Alignment.Center) {
                    UsageCenteredMessage(
                        message = displayState.message,
                        actionLabel = if (onRetry != null) stringResource(R.string.action_retry) else null,
                        onAction = onRetry,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (ptrEnabled) {
                    PullToRefreshDefaults.Indicator(
                        state = pullState,
                        isRefreshing = isRefreshing,
                        modifier = Modifier.align(Alignment.TopCenter),
                    )
                }
            }
            UsageAccountDisplayState.MissingAccount -> Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .pullToRefresh(
                        isRefreshing = isRefreshing,
                        state = pullState,
                        enabled = ptrEnabled,
                        onRefresh = { onRefresh?.invoke() },
                    ),
            ) {
                Box(modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()), contentAlignment = Alignment.Center) {
                    UsageCenteredMessage(
                        message = stringResource(R.string.usage_account_missing),
                        actionLabel = if (onRetry != null || onRefresh != null) stringResource(R.string.action_retry) else null,
                        onAction = onRefresh ?: onRetry,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (ptrEnabled) {
                    PullToRefreshDefaults.Indicator(
                        state = pullState,
                        isRefreshing = isRefreshing,
                        modifier = Modifier.align(Alignment.TopCenter),
                    )
                }
            }
            is UsageAccountDisplayState.Ready -> {
                val account = displayState.detail.account
                val selectedWindow = displayState.detail.selectedWindow
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .pullToRefresh(
                            isRefreshing = isRefreshing,
                            state = pullState,
                            enabled = ptrEnabled,
                            onRefresh = { onRefresh?.invoke() },
                        ),
                ) {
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
                    if (ptrEnabled) {
                        PullToRefreshDefaults.Indicator(
                            state = pullState,
                            isRefreshing = isRefreshing,
                            modifier = Modifier.align(Alignment.TopCenter),
                        )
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
            title = { Text(stringResource(R.string.usage_account_reset_credit_title), style = MaterialTheme.typography.titleLarge, color = colors.foreground) },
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
                    Text(stringResource(R.string.usage_account_reset_credit_confirm), style = MaterialTheme.typography.labelLarge)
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
                val a11yLabel = stringResource(
                    if (emailRevealed) R.string.usage_account_hide_email_a11y else R.string.usage_account_reveal_email_a11y,
                )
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
                Text(stringResource(R.string.usage_account_zero_spend_cap), style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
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
                text = stringResource(R.string.usage_limits_percent_left, window.remainingPercent),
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
                Text(stringResource(R.string.usage_account_even_pace, evenPace), style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
            }
            val restores = window.restoresPercent
            if (restores != null && restores > 0) {
                Text(stringResource(R.string.usage_account_restores_pool, restores), style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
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
    val tr = appCopy()
    val colors = GoatTheme.colors
    val summaryText = if (credits.bankedCount > 0) {
        val countFormatted = UsageFormatting.formatCount(credits.bankedCount)
        val banked = if (credits.bankedCount == 1) {
            stringResource(R.string.usage_account_reset_credits_banked_one, countFormatted)
        } else {
            stringResource(R.string.usage_account_reset_credits_banked_many, countFormatted)
        }
        val expiry = credits.nextExpiresAtEpochMs?.let {
            " · ${stringResource(R.string.usage_account_reset_credits_next_expires, UsageFormatting.formatDuration(it - nowEpochMs))}"
        }.orEmpty()
        "$banked$expiry"
    } else {
        stringResource(R.string.usage_account_reset_credits_none)
    }
    val fallbackWindowLabel = stringResource(R.string.usage_account_reset_window)
    val fallbackWindowConfirm = stringResource(R.string.usage_account_reset_window_confirm)
    val options = when {
        credits.options.isNotEmpty() -> credits.options
        credits.bankedCount > 0 -> listOf(
            UsageResetCreditOption(
                creditId = "",
                label = fallbackWindowLabel,
                remainingCount = credits.bankedCount,
                expiresAtEpochMs = credits.nextExpiresAtEpochMs,
                confirmDescription = fallbackWindowConfirm,
            ),
        )
        else -> emptyList()
    }

    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.usage_account_reset_credits_title), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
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
                        val availablePart = stringResource(
                            R.string.usage_account_reset_available,
                            UsageFormatting.formatCount(option.remainingCount),
                        )
                        val expiresPart = option.expiresAtEpochMs?.let {
                            stringResource(R.string.usage_account_reset_expires_in, UsageFormatting.formatDuration(it - nowEpochMs))
                        }
                        val detail = listOfNotNull(availablePart, expiresPart).joinToString(" · ")
                        Text(detail, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted)
                    }
                    Button(
                        onClick = { onRequestRedeem(option) },
                        enabled = !isResetting && credits.canManageProviders && option.remainingCount > 0,
                        colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            stringResource(if (isResetting) R.string.usage_account_reset_using else R.string.usage_account_reset_use),
                            style = MaterialTheme.typography.labelLarge,
                        )
                    }
                }
            }
            if (!credits.canManageProviders) {
                Text(stringResource(R.string.usage_account_cannot_manage), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            if (!resetFeedback.isNullOrBlank()) {
                Surface(
                    color = if (resetFeedbackIsError) colors.dangerSurface else colors.statusOnlineSurface,
                    border = BorderStroke(GoatTokens.BorderWidth, if (resetFeedbackIsError) colors.dangerBorder else colors.border),
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = tr.phrase(resetFeedback),
                        style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                        color = if (resetFeedbackIsError) colors.danger else colors.statusOnline,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    )
                }
            }
        }
    }
}
