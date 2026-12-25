package si.goat.mobile.navigation

import androidx.activity.compose.BackHandler
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.input.pointer.pointerInput
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.LibrarySectionId
import si.goat.mobile.core.models.WorkspaceSnapshot
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.AccountCircle
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.graphics.vector.rememberVectorPainter
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.navigation.chrome.GoatChromeBackdrop
import si.goat.mobile.designsystem.components.GoatFloatingSurface

/**
 * Pure presentation summary matching RN `AccountMenuPopover.tsx:161-173`
 * (`"No hosts paired"` / `"1 of 1 paired host online"` / `"2 of 3 paired hosts online"`).
 */
internal fun formatPairedHostsStatus(
    onlineCount: Int,
    totalCount: Int,
): String {
    val safeTotal = totalCount.coerceAtLeast(0)
    val safeOnline = onlineCount.coerceIn(0, safeTotal)
    return when (safeTotal) {
        0 -> "No hosts paired"
        1 -> "$safeOnline of 1 paired host online"
        else -> "$safeOnline of $safeTotal paired hosts online"
    }
}

/**
 * Pure item list for the Account popover so unit tests can assert RN 1:1 ordering and badges
 * without booting a Compose hierarchy.
 */
internal enum class AccountMenuEntryId {
    ACCOUNT,
    PAIRED_HOSTS,
    PULL_REQUESTS,
    MEDIA_STUDIO,
    USAGE,
    SETTINGS,
    PAIR_MACHINE,
}

internal data class AccountMenuEntrySpec(
    val id: AccountMenuEntryId,
    val label: String,
    val badge: String? = null,
    val group: Int,
)

internal fun buildAccountMenuEntries(
    pairedHostCount: Int,
    openPrCount: Int,
    canOpenMediaStudio: Boolean,
): List<AccountMenuEntrySpec> = buildList {
    add(AccountMenuEntrySpec(AccountMenuEntryId.ACCOUNT, "Account", group = 0))
    add(
        AccountMenuEntrySpec(
            id = AccountMenuEntryId.PAIRED_HOSTS,
            label = "Paired hosts",
            badge = pairedHostCount.takeIf { it > 0 }?.toString(),
            group = 0,
        ),
    )
    add(
        AccountMenuEntrySpec(
            id = AccountMenuEntryId.PULL_REQUESTS,
            label = "Pull requests",
            badge = openPrCount.takeIf { it > 0 }?.toString(),
            group = 0,
        ),
    )
    if (canOpenMediaStudio && pairedHostCount > 0) {
        add(AccountMenuEntrySpec(AccountMenuEntryId.MEDIA_STUDIO, "Media Studio", group = 0))
    }
    add(AccountMenuEntrySpec(AccountMenuEntryId.USAGE, "Usage", group = 0))
    add(AccountMenuEntrySpec(AccountMenuEntryId.SETTINGS, "Settings", group = 1))
    add(AccountMenuEntrySpec(AccountMenuEntryId.PAIR_MACHINE, "Pair a machine", group = 1))
}

/**
 * RN `AccountMenuPopover` (AccountMenuPopover.tsx:135-355) in the native iOS app's shape
 * (AccountMenuPopover.swift): a dimmed backdrop and a 310dp floating card under the header, radius 24, with the
 * workspace summary, then the account rows and the Settings rows. [pickingMachine] swaps the rows for RN's
 * Media Studio machine list (:272-291). The caller closes the menu on Back, on the backdrop and before a row's
 * action runs (:181-192).
 */
@Composable
fun AccountMenuPopover(
    rows: AccountMenuRows,
    status: MachineStatus,
    hosts: List<HostConnectionSummary>,
    mediaStudioBadge: String?,
    pairedHostsBadge: Int,
    pickingMachine: Boolean,
    onPickingMachineChange: (Boolean) -> Unit,
    onClose: () -> Unit,
    onRow: (AccountMenuRow) -> Unit,
    onPickMachine: (HostConnectionSummary) -> Unit,
    pullRequestsBadge: Int = 0,
) {
    val colors = GoatTheme.colors
    val statusTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val displayName = stringResource(R.string.account_menu_display_name)
    Box(Modifier.fillMaxSize()) {
        GoatChromeBackdrop(label = stringResource(R.string.account_menu_close), onDismiss = onClose)
        GoatFloatingSurface(
            shape = RoundedCornerShape(24.dp),
            modifier = Modifier
                .padding(top = maxOf(statusTop, 16.dp) + GoatTokens.HeaderRowHeight, start = 16.dp, end = 16.dp)
                .widthIn(max = 310.dp)
                .fillMaxWidth()
                .semantics { paneTitle = displayName }
                // A tap on the card outside a row keeps the menu open (RN AccountMenuPopover.tsx:226-271; N14-304).
                .pointerInput(Unit) { detectTapGestures { } },
        ) {
            // RN's card is GlassSurface with fallbackClassName "bg-card": opaque card on Android, so the rows under
            // the menu never show through (AccountMenuPopover.tsx:242-244, GlassSurface.tsx:135-136).
            Column(
                Modifier
                    .background(color = colors.card)
                    .verticalScroll(rememberScrollState()),
            ) {
                MenuHeader(displayName, status)
                Hairline()
                if (pickingMachine) {
                    Column(Modifier.padding(vertical = 4.dp)) {
                        MenuRow(rememberVectorPainter(Icons.AutoMirrored.Outlined.KeyboardArrowLeft), stringResource(R.string.action_back)) {
                            onPickingMachineChange(false)
                        }
                        hosts.forEach { host ->
                            MenuRow(rememberVectorPainter(Icons.Outlined.Computer), host.name.ifBlank { host.id }) { onPickMachine(host) }
                        }
                    }
                } else {
                    if (rows.primary.isNotEmpty()) {
                        Column(Modifier.padding(vertical = 4.dp)) {
                            rows.primary.forEach { row ->
                                val badge = when (row) {
                                    AccountMenuRow.PAIRED_HOSTS -> pairedHostsBadge.takeIf { it > 0 }?.toString()
                                    AccountMenuRow.PULL_REQUESTS -> pullRequestsBadge.takeIf { it > 0 }?.toString()
                                    AccountMenuRow.MEDIA_STUDIO -> mediaStudioBadge
                                    else -> null
                                }
                                MenuRow(rowIcon(row), rowLabel(row), badge) { onRow(row) }
                            }
                        }
                    }
                    if (rows.primary.isNotEmpty() && rows.secondary.isNotEmpty()) Hairline()
                    if (rows.secondary.isNotEmpty()) {
                        Column(Modifier.padding(vertical = 4.dp)) {
                            rows.secondary.forEach { row -> MenuRow(rowIcon(row), rowLabel(row)) { onRow(row) } }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MenuHeader(displayName: String, status: MachineStatus) {
    val colors = GoatTheme.colors
    val statusText = when (status) {
        MachineStatus.NoHosts -> stringResource(R.string.account_menu_no_hosts)
        is MachineStatus.Online ->
            pluralStringResource(R.plurals.account_menu_hosts_online, status.total, status.online, status.total)
    }
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(40.dp).background(colors.primary, CircleShape), contentAlignment = Alignment.Center) {
            Text(displayName.take(1).uppercase(), fontSize = 16.sp, fontWeight = FontWeight.SemiBold, color = colors.onPrimary)
        }
        Column(Modifier.weight(1f)) {
            Text(displayName, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = colors.foreground, maxLines = 1)
            Text(
                statusText,
                fontSize = 12.sp,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
    }
}

@Composable
private fun Hairline() {
    Box(Modifier.fillMaxWidth().height(GoatTokens.BorderWidth).background(GoatTheme.colors.border))
}

@Composable
private fun MenuRow(icon: Painter, label: String, badge: String? = null, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onClick)
            .clearAndSetSemantics {
                contentDescription = label
                if (badge != null) stateDescription = badge
            }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(19.dp))
        }
        Text(label, fontSize = 15.sp, fontWeight = FontWeight.Medium, color = colors.foreground, maxLines = 1, modifier = Modifier.weight(1f))
        if (badge != null) {
            Text(badge, fontSize = 14.sp, fontWeight = FontWeight.Medium, color = colors.foregroundMuted, maxLines = 1)
        }
        Icon(
            Icons.AutoMirrored.Outlined.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundTertiary,
            modifier = Modifier.size(16.dp),
        )
    }
}

@Composable
private fun rowLabel(row: AccountMenuRow): String = stringResource(
    when (row) {
        AccountMenuRow.ACCOUNT -> R.string.account_menu_account
        AccountMenuRow.PAIRED_HOSTS -> R.string.account_menu_paired_hosts
        AccountMenuRow.PULL_REQUESTS -> R.string.account_menu_pull_requests
        AccountMenuRow.MEDIA_STUDIO -> R.string.account_menu_media_studio
        AccountMenuRow.USAGE -> R.string.account_menu_usage
        AccountMenuRow.SETTINGS -> R.string.account_menu_settings
        AccountMenuRow.PAIR_MACHINE -> R.string.account_menu_pair_machine
    },
)

/** RN row glyphs (person.crop.circle, desktopcomputer, arrow.triangle.pull, photo.on.rectangle, chart.bar.xaxis, gearshape, qrcode.viewfinder). */
@Composable
private fun rowIcon(row: AccountMenuRow): Painter = when (row) {
    AccountMenuRow.ACCOUNT -> rememberVectorPainter(Icons.Outlined.AccountCircle)
    AccountMenuRow.PAIRED_HOSTS -> rememberVectorPainter(Icons.Outlined.Computer)
    AccountMenuRow.PULL_REQUESTS -> painterResource(R.drawable.ic_goat_pull_requests)
    AccountMenuRow.MEDIA_STUDIO -> rememberVectorPainter(Icons.Outlined.PhotoLibrary)
    AccountMenuRow.USAGE -> painterResource(R.drawable.ic_goat_usage)
    AccountMenuRow.SETTINGS -> painterResource(R.drawable.ic_goat_settings)
    AccountMenuRow.PAIR_MACHINE -> rememberVectorPainter(Icons.Outlined.QrCodeScanner)
}

/** RN AccountMenuPopover over the whole workspace (AccountMenuPopover.tsx:109-355). */
@Composable
internal fun WorkspaceAccountMenu(
    open: Boolean,
    onClose: () -> Unit,
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    hooks: WorkspaceComposerHooks,
) {
    var pickingMachine by rememberSaveable { mutableStateOf(false) }
    val close = {
        pickingMachine = false
        onClose()
    }
    val topKey = navigator.stack.lastOrNull()?.key
    var openedOver by remember { mutableStateOf(topKey) }
    LaunchedEffect(open) { if (open) openedOver = topKey }
    LaunchedEffect(topKey) { if (open && topKey != openedOver) close() }
    if (!open) return
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    BackHandler { close() }
    val hosts = snapshot.hosts
    val openPrCount = snapshot.librarySections.firstOrNull { it.id == LibrarySectionId.PULL_REQUESTS }?.itemCount ?: 0
    AccountMenuPopover(
        rows = accountMenuRows(navigator::canOpen, hosts.size),
        status = machineStatus(hosts),
        hosts = hosts,
        mediaStudioBadge = mediaStudioBadge(hosts, hooks.selectedMachineId),
        pairedHostsBadge = hosts.size,
        pickingMachine = pickingMachine,
        onPickingMachineChange = { pickingMachine = it },
        onClose = close,
        onRow = { row ->
            val mediaTarget = mediaStudioTarget(hosts, hooks.selectedMachineId)
            if (row == AccountMenuRow.MEDIA_STUDIO && mediaTarget == null) {
                pickingMachine = true
            } else {
                close()
                openAccountMenuRow(navigator, row, mediaTarget, hasSavedMachine = hosts.isNotEmpty())
            }
        },
        onPickMachine = { host ->
            close()
            navigator.navigate(GoatRoute.MediaStudio(host.id))
        },
        pullRequestsBadge = openPrCount,
    )
}

internal fun openAccountMenuRow(navigator: GoatNavigator, row: AccountMenuRow, mediaTarget: String?, hasSavedMachine: Boolean = false) {
    fun page(name: GoatRouteName, params: GoatRouteParams = GoatRouteParams.None) {
        val route = GoatRoute.settingsPageRoute(name, params) ?: return
        navigator.navigate(route)
    }
    when (row) {
        AccountMenuRow.ACCOUNT -> page(GoatRouteName.SettingsAccount)
        AccountMenuRow.PAIRED_HOSTS -> page(GoatRouteName.SettingsEnvironments)
        AccountMenuRow.PULL_REQUESTS -> navigator.navigate(GoatRoute.PullRequests)
        AccountMenuRow.MEDIA_STUDIO -> mediaTarget?.let { navigator.navigate(GoatRoute.MediaStudio(it)) }
        AccountMenuRow.USAGE -> page(GoatRouteName.SettingsUsage)
        AccountMenuRow.SETTINGS -> navigator.navigate(GoatRoute.Settings)
        AccountMenuRow.PAIR_MACHINE -> page(
            GoatRouteName.SettingsEnvironmentNew,
            if (hasSavedMachine) GoatRouteParams(mapOf("intent" to ConnectHubIntent.ADD_SERVER.wire)) else GoatRouteParams.None,
        )
    }
}

/** RN thread routes name the machine; preserve environmentId even for archived/remote threads (`S1-04`). */
internal fun threadRefFor(threadId: String, snapshot: WorkspaceSnapshot): GoatThreadRef {
    val matched = snapshot.threads.firstOrNull { it.id == threadId }
    val parsed = RustWave2WireAndFindAdapter.parseHostScopedId(threadId)
    val resolvedEnv = matched?.environmentId?.takeIf { it.isNotBlank() }
        ?: parsed.environmentId?.takeIf { it.isNotBlank() }
        ?: (snapshot.connectionState as? CoreConnectionState.Connected)?.environmentId?.takeIf { it.isNotBlank() }
        ?: snapshot.hosts.firstOrNull { it.isActive }?.id
        ?: ""
    val resolvedTid = if (parsed.isScoped && parsed.threadId.isNotBlank()) parsed.threadId else threadId
    return GoatThreadRef(environmentId = resolvedEnv, threadId = resolvedTid)
}
