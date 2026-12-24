package si.goat.mobile.features.usage

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

private const val LOW_REMAINING_THRESHOLD = 10

@Composable
fun UsageLimitsPane(
    state: UsageScreenUiState,
    onOpenAccount: (accountKey: String, windowId: String?, windowKind: UsageLimitWindowKind?) -> Unit,
    onEnableCursorKeychain: (environmentId: String) -> Unit,
    onOpenExternalUrl: (String) -> Unit,
    onRetry: (() -> Unit)? = null,
    scrollToTopNonce: Int = 0,
    modifier: Modifier = Modifier,
) {
    if (state.limitsContentPhase == UsageContentPhase.LOADING) {
        UsageCenteredMessage(message = stringResource(R.string.usage_limits_loading), modifier = modifier.fillMaxSize())
        return
    }
    if (state.isNotAttached || (!state.errorMessage.isNullOrBlank() && state.snapshot == null)) {
        UsageCenteredMessage(
            message = state.limitsEmptyMessage ?: GoatCoreClient.USAGE_NOT_ATTACHED_REASON,
            actionLabel = if (!state.isNotAttached && onRetry != null) stringResource(R.string.action_retry) else null,
            onAction = if (!state.isNotAttached) onRetry else null,
            modifier = modifier.fillMaxSize(),
        )
        return
    }

    val notices = state.snapshot?.limitNotices.orEmpty()
    val failedLabels = state.snapshot?.limitRefreshFailedLabels.orEmpty()
    val cursorEnvs = state.mergedSeries?.cursorKeychainEnvs.orEmpty()
    val externalLinks = state.mergedSeries?.externalUsageLinks.orEmpty()
    val groupsByProvider = linkedMapOf<UsageProviderKind, MutableList<UsageLimitGroup>>().apply {
        for (group in state.limitGroups) getOrPut(group.provider) { mutableListOf() }.add(group)
    }
    val orderedProviders = UsageProviderKind.displayOrder.filter { it in groupsByProvider }
    val peers = state.visibleLimitPeers
    val collapsedPeers = state.collapsedEmptyLimitPeers
    val hasContent = orderedProviders.isNotEmpty() || peers.isNotEmpty() || collapsedPeers.isNotEmpty() ||
        notices.isNotEmpty() || failedLabels.isNotEmpty() || cursorEnvs.isNotEmpty() || externalLinks.isNotEmpty()

    if (!hasContent) {
        val emptyCopy = if (state.environments.isEmpty() || state.selectedEnvironmentIds?.isEmpty() == true) {
            stringResource(R.string.usage_limits_select_env)
        } else {
            stringResource(R.string.usage_limits_no_provider)
        }
        UsageCenteredMessage(message = emptyCopy, modifier = modifier.fillMaxSize())
        return
    }

    val cursorInsertAt = maxOf(
        orderedProviders.indexOf(UsageProviderKind.CODEX),
        orderedProviders.indexOf(UsageProviderKind.CLAUDE),
    ) + 1
    val listState = rememberLazyListState()
    LaunchedEffect(scrollToTopNonce) {
        if (scrollToTopNonce > 0) {
            listState.animateScrollToItem(0)
        }
    }

    LazyColumn(
        state = listState,
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (notices.isNotEmpty() || failedLabels.isNotEmpty()) {
            item(key = "limits-alerts") { LimitsAlertCard(notices = notices, failedLabels = failedLabels) }
        }
        orderedProviders.forEachIndexed { index, provider ->
            if (cursorEnvs.isNotEmpty() && index == cursorInsertAt) {
                item(key = "cursor-keychain-prompt") {
                    CursorKeychainPromptCard(cursorEnvs, state.enablingCursorEnvId, onEnableCursorKeychain)
                }
            }
            item(key = "provider-${provider.id}") {
                ProviderLimitsSection(
                    provider = provider,
                    groups = groupsByProvider[provider].orEmpty(),
                    nowEpochMs = state.nowEpochMs,
                    onOpenAccount = onOpenAccount,
                )
            }
        }
        if (cursorEnvs.isNotEmpty() && cursorInsertAt >= orderedProviders.size) {
            item(key = "cursor-keychain-prompt-tail") {
                CursorKeychainPromptCard(cursorEnvs, state.enablingCursorEnvId, onEnableCursorKeychain)
            }
        }
        items(items = externalLinks, key = { "external-${it.url}" }) { link ->
            ExternalUsageLinkCard(link = link, onOpenExternalUrl = onOpenExternalUrl)
        }
        items(items = peers, key = { "peer-${it.nodeId}" }) { peer ->
            PeerLimitsSection(peer = peer, nowEpochMs = state.nowEpochMs)
        }
        if (collapsedPeers.isNotEmpty()) {
            item(key = "peers-empty-summary") {
                EmptyLimitPeersSummaryCard(peers = collapsedPeers)
            }
        }
    }
}

@Composable
private fun LimitsAlertCard(notices: List<String>, failedLabels: List<String>) {
    val colors = GoatTheme.colors
    val refreshFailedLine = if (failedLabels.isNotEmpty()) {
        stringResource(R.string.usage_limits_refresh_failed, failedLabels.joinToString(", "))
    } else {
        null
    }
    val lines = buildList {
        addAll(notices)
        refreshFailedLine?.let(::add)
    }
    Surface(
        color = colors.warningSurface,
        border = BorderStroke(GoatTokens.BorderWidth, colors.warningBorder),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        modifier = Modifier.fillMaxWidth().semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Icon(Icons.Rounded.WarningAmber, contentDescription = null, tint = colors.warning, modifier = Modifier.size(18.dp))
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                for (line in lines) {
                    Text(line, style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium), color = colors.warning)
                }
            }
        }
    }
}

@Composable
private fun ProviderLimitsSection(
    provider: UsageProviderKind,
    groups: List<UsageLimitGroup>,
    nowEpochMs: Long,
    onOpenAccount: (accountKey: String, windowId: String?, windowKind: UsageLimitWindowKind?) -> Unit,
) {
    val colors = GoatTheme.colors
    val barColor = usageProviderInk(provider, colors)
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(
            modifier = Modifier.padding(horizontal = 4.dp).semantics(mergeDescendants = true) { heading() },
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatProviderGlyph(provider = provider.id, size = 18.dp, tint = colors.foreground)
            Text(provider.label, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        }
        for (group in groups) {
            LimitGroupCard(group = group, barColor = barColor, nowEpochMs = nowEpochMs, onOpenAccount = onOpenAccount)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LimitGroupCard(
    group: UsageLimitGroup,
    barColor: Color,
    nowEpochMs: Long,
    onOpenAccount: (accountKey: String, windowId: String?, windowKind: UsageLimitWindowKind?) -> Unit,
) {
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Surface(
                    color = colors.secondarySurface,
                    shape = RoundedCornerShape(6.dp),
                    modifier = Modifier.align(Alignment.CenterVertically),
                ) {
                    Text(
                        text = localizedLimitOriginLabel(group.origin),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
                Text(
                    text = group.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.align(Alignment.CenterVertically),
                )
            }
            group.detail?.takeIf { it.isNotBlank() }?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            group.openCodexReadings?.takeIf { it.isNotBlank() }?.let {
                Text(
                    stringResource(R.string.usage_limits_opencodex_reports, it),
                    style = MaterialTheme.typography.bodySmall.tabular(),
                    color = colors.foregroundMuted,
                )
            }
            if (group.groupWindows.isNotEmpty() && (group.origin == UsageLimitOriginKind.POOL || group.accounts.size != 1)) {
                val summary = group.groupWindows.map { w ->
                    "${w.label} ${stringResource(R.string.usage_limits_percent_left, w.remainingPercent)}"
                }.joinToString(" · ")
                Text(summary, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted)
            }
            group.unreadableReason?.takeIf { it.isNotBlank() }?.let {
                Text(
                    text = stringResource(R.string.usage_limits_pool_unreadable, it),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.warning,
                )
            }
            for (block in group.poolBlocks) {
                Text(block, style = MaterialTheme.typography.labelMedium, color = colors.danger)
            }
            if (group.accounts.isEmpty() && group.unreadableReason == null) {
                Text(
                    stringResource(R.string.usage_limits_no_accounts),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        for (account in group.accounts) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            LimitAccountRow(
                account = account,
                barColor = barColor,
                nowEpochMs = nowEpochMs,
                onClick = {
                    val first = account.windows.firstOrNull() ?: group.groupWindows.firstOrNull()
                    onOpenAccount(account.key, first?.id, first?.kind)
                },
            )
        }
    }
}

@Composable
private fun LimitAccountRow(
    account: UsageLimitAccount,
    barColor: Color,
    nowEpochMs: Long,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val displayLabel = maskedAccountDisplayName(account)
    val details = localizedAccountDetails(account, nowEpochMs)
    val statusLabel = localizedAccountStatusLabel(account.status)
    val windowA11yParts = account.windows.map { w ->
        "${w.label} ${stringResource(R.string.usage_limits_percent_left, w.remainingPercent)}"
    }
    val a11y = buildString {
        append("$displayLabel, $statusLabel")
        for (part in windowA11yParts) append(", $part")
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) { contentDescription = a11y }
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = displayLabel,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            AccountStatusBadge(account.status, colors)
        }
        if (details.isNotEmpty()) {
            Text(
                text = details.joinToString(" · "),
                style = MaterialTheme.typography.bodySmall.tabular(),
                color = colors.foregroundMuted,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        for (window in account.windows) {
            UsageQuotaRow(window.label, window, nowEpochMs, barColor)
        }
    }
}

@Composable
private fun AccountStatusBadge(status: UsageLimitAccountStatus, colors: GoatColorTokens) {
    val fg = when (status) {
        UsageLimitAccountStatus.READY -> colors.foreground
        UsageLimitAccountStatus.BLOCKED -> colors.danger
        UsageLimitAccountStatus.REAUTH -> colors.warning
        UsageLimitAccountStatus.UNKNOWN, UsageLimitAccountStatus.PAUSED -> colors.foregroundMuted
    }
    Surface(color = colors.secondarySurface, shape = RoundedCornerShape(6.dp)) {
        Text(
            text = localizedAccountStatusLabel(status),
            style = MaterialTheme.typography.labelMedium,
            color = fg,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
        )
    }
}

@Composable
fun UsageQuotaRow(
    label: String,
    window: UsageLimitWindow,
    nowEpochMs: Long,
    barColor: Color,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val remaining = window.remainingPercent
    val countdown = UsageFormatting.formatResetCountdown(window.resetsAtEpochMs, nowEpochMs)
    val evenPace = evenPaceRemainingPercent(window, nowEpochMs)

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Text(
                text = stringResource(R.string.usage_limits_percent_left, remaining),
                style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                color = if (remaining <= LOW_REMAINING_THRESHOLD) colors.danger else colors.foreground,
                maxLines = 1,
            )
            countdown?.let {
                Text(it, style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = GoatTokens.TabularFontFeature), color = colors.foregroundMuted, maxLines = 1)
            }
        }
        UsageQuotaBar(remaining, barColor, evenPace)
    }
}

@Composable
fun UsageQuotaBar(
    remainingPercent: Int,
    barColor: Color,
    evenPaceRemainingPercent: Int?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val clamped = remainingPercent.coerceIn(0, 100)
    val fill = if (clamped <= LOW_REMAINING_THRESHOLD) colors.danger else barColor
    val track = colors.foregroundMuted.copy(alpha = 0.16f)
    val markerInk = colors.foreground

    Box(modifier = modifier.fillMaxWidth().height(12.dp), contentAlignment = Alignment.CenterStart) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            val barH = 6.dp.toPx()
            val top = (size.height - barH) / 2f
            val corner = CornerRadius(barH / 2f, barH / 2f)
            drawRoundRect(track, Offset(0f, top), Size(size.width, barH), corner)
            val fillW = (size.width * (clamped / 100f)).coerceIn(0f, size.width)
            if (fillW > 0f) drawRoundRect(fill, Offset(0f, top), Size(fillW, barH), corner)
            if (evenPaceRemainingPercent != null && size.width > 0f) {
                val mw = 2.dp.toPx()
                val mh = 12.dp.toPx()
                val x = (size.width * (evenPaceRemainingPercent.coerceIn(0, 100) / 100f) - mw / 2f)
                    .coerceIn(0f, (size.width - mw).coerceAtLeast(0f))
                drawRoundRect(markerInk, Offset(x, (size.height - mh) / 2f), Size(mw, mh), CornerRadius(mw / 2f, mw / 2f))
            }
        }
    }
}

@Composable
private fun CursorKeychainPromptCard(
    environments: List<UsageEnvironmentSummary>,
    enablingEnvId: String?,
    onEnable: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                GoatProviderGlyph(provider = UsageProviderKind.CURSOR.id, size = 18.dp, tint = colors.foreground)
                Text(UsageProviderKind.CURSOR.label, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            }
            Text(
                text = stringResource(R.string.usage_limits_cursor_keychain_desc),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            for (env in environments) {
                val label = when {
                    enablingEnvId == env.environmentId -> stringResource(R.string.usage_limits_cursor_enabling)
                    environments.size == 1 -> stringResource(R.string.usage_limits_cursor_enable)
                    else -> stringResource(R.string.usage_limits_cursor_enable_on, env.label)
                }
                Button(
                    onClick = { onEnable(env.environmentId) },
                    enabled = enablingEnvId == null,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(label, style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

@Composable
private fun ExternalUsageLinkCard(link: UsageExternalLink, onOpenExternalUrl: (String) -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(tr.phrase(link.label), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            if (link.accounts.isNotEmpty()) {
                Text(link.accounts.joinToString(", "), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            link.message?.takeIf { it.isNotBlank() }?.let {
                Text(tr.phrase(it), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
            TextButton(
                onClick = { onOpenExternalUrl(link.url) },
                contentPadding = PaddingValues(horizontal = 0.dp, vertical = 8.dp),
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(stringResource(R.string.usage_limits_manage_usage), style = MaterialTheme.typography.labelLarge, color = colors.link)
            }
        }
    }
}

@Composable
private fun EmptyLimitPeersSummaryCard(peers: List<UsagePeerMachine>) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val summary = UsageFormatting.emptyLimitPeersSummary(peers)
    val detail = UsageFormatting.emptyLimitPeersDetail(peers)
    UsageInsetCard {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(summary, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                Icon(
                    imageVector = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
            }
            if (expanded) {
                peers.forEach { peer ->
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = peer.name,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            text = if (peer.online) UsageFormatting.noReadingLabel() else stringResource(R.string.common_offline),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PeerLimitsSection(peer: UsagePeerMachine, nowEpochMs: Long) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(
            text = peer.name,
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier.padding(horizontal = 4.dp).semantics { heading() },
        )
        if (!peer.online || peer.limitGroups.isEmpty()) {
            Text(
                text = if (peer.online) UsageFormatting.noReadingLabel() else stringResource(R.string.common_offline),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
        for (group in peer.limitGroups) {
            val barColor = usageProviderInk(group.provider, colors)
            val windows = group.accounts.flatMap { it.windows }.ifEmpty { group.groupWindows }
            val acctLabel = group.accounts.firstOrNull()?.let(::maskedAccountDisplayName)
                ?: group.title.takeIf { it.isNotBlank() && it != group.provider.label }?.let(UsageFormatting::maskAccountEmail)
            UsageInsetCard {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        GoatProviderGlyph(provider = group.provider.id, size = 18.dp, tint = colors.foreground)
                        Text(group.provider.label, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        acctLabel?.takeIf { it.isNotBlank() }?.let {
                            Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    if (windows.isEmpty() || peer.stale || !peer.online) {
                        Surface(color = colors.secondarySurface, shape = RoundedCornerShape(6.dp)) {
                            Text(
                                text = if (windows.isNotEmpty()) {
                                    stringResource(R.string.usage_limits_last_known)
                                } else {
                                    UsageFormatting.noReadingLabel()
                                },
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                            )
                        }
                    }
                    for (window in windows) UsageQuotaRow(window.label, window, nowEpochMs, barColor)
                }
            }
        }
    }
}

internal fun maskedAccountDisplayName(account: UsageLimitAccount): String {
    val rawName = account.displayName.trim()
    if (rawName.isNotEmpty()) return if ('@' in rawName) UsageFormatting.maskAccountEmail(rawName) else rawName
    val email = account.email?.trim().orEmpty()
    return if (email.isNotEmpty()) UsageFormatting.maskAccountEmail(email) else account.provider.label
}

@Composable
private fun localizedLimitOriginLabel(origin: UsageLimitOriginKind): String = when (origin) {
    UsageLimitOriginKind.POOL -> stringResource(R.string.usage_limits_origin_pool)
    UsageLimitOriginKind.LOGIN -> stringResource(R.string.usage_limits_origin_login)
    UsageLimitOriginKind.PROXY -> stringResource(R.string.usage_limits_origin_proxy)
}

@Composable
private fun localizedAccountStatusLabel(status: UsageLimitAccountStatus): String = when (status) {
    UsageLimitAccountStatus.READY -> stringResource(R.string.usage_limits_status_ready)
    UsageLimitAccountStatus.BLOCKED -> stringResource(R.string.usage_limits_status_blocked)
    UsageLimitAccountStatus.REAUTH -> stringResource(R.string.usage_limits_status_reauth)
    UsageLimitAccountStatus.PAUSED -> stringResource(R.string.usage_limits_status_paused)
    UsageLimitAccountStatus.UNKNOWN -> stringResource(R.string.usage_limits_status_unknown)
}

@Composable
private fun localizedAccountDetails(account: UsageLimitAccount, nowEpochMs: Long): List<String> {
    val plan = account.plan?.trim().orEmpty()
    val blockedText = if (account.status == UsageLimitAccountStatus.BLOCKED) {
        val until = account.blockedUntilEpochMs
        if (until == null) {
            stringResource(R.string.usage_limits_release_unknown)
        } else {
            stringResource(R.string.usage_limits_frees_in, UsageFormatting.formatDuration(until - nowEpochMs))
        }
    } else {
        null
    }
    val alsoViaText = if (account.alsoVia.isNotEmpty()) {
        stringResource(R.string.usage_limits_also_via, account.alsoVia.joinToString(", "))
    } else {
        null
    }
    return buildList {
        if (plan.isNotEmpty() && !account.displayName.contains(plan, ignoreCase = true)) add(plan)
        blockedText?.let(::add)
        account.note?.trim()?.takeIf { it.isNotEmpty() }?.let(::add)
        alsoViaText?.let(::add)
    }
}
