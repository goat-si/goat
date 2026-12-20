package si.goat.mobile.ui.workspace

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.AccountCircle
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import si.goat.mobile.R
import si.goat.mobile.core.HostConnectionSummary
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatRadius
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.theme.GoatType
import si.goat.mobile.ui.theme.hairline
import si.goat.mobile.ui.theme.icon
import si.goat.mobile.ui.theme.iconMuted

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
 * Top-left anchored 100% opaque Account popover mirroring RN `AccountMenuPopover.tsx`
 * (`Home--account-popover-paired.png`, `INV-06`).
 */
@Composable
internal fun AccountMenuPopover(
    open: Boolean,
    accountInitial: String,
    hosts: List<HostConnectionSummary>,
    openPrCount: Int,
    canOpenMediaStudio: Boolean,
    onDismiss: () -> Unit,
    onOpenAccount: () -> Unit,
    onOpenPairedHosts: () -> Unit,
    onOpenPullRequests: () -> Unit,
    onOpenMediaStudio: (environmentId: String) -> Unit,
    onOpenUsage: () -> Unit,
    onOpenSettings: () -> Unit,
    onOpenPairMachine: () -> Unit,
) {
    if (!open) return

    val colors = GoatTheme.colors
    var pickingMediaMachine by remember { mutableStateOf(false) }
    val pairedCount = hosts.size
    val onlineCount = hosts.count { it.isOnline }
    val initial = accountInitial.trim().take(1).uppercase().ifEmpty { "G" }
    val statusLine = formatPairedHostsStatus(onlineCount = onlineCount, totalCount = pairedCount)
    val entries = remember(pairedCount, openPrCount, canOpenMediaStudio) {
        buildAccountMenuEntries(
            pairedHostCount = pairedCount,
            openPrCount = openPrCount,
            canOpenMediaStudio = canOpenMediaStudio,
        )
    }

    val closeAll = {
        pickingMediaMachine = false
        onDismiss()
    }

    val runAndClose: (() -> Unit) -> Unit = { action ->
        closeAll()
        action()
    }

    val handleMediaStudioClick = {
        val singleHost = hosts.singleOrNull()
        val activeHost = hosts.firstOrNull { it.isActive }
        when {
            singleHost != null -> runAndClose { onOpenMediaStudio(singleHost.id) }
            hosts.size > 1 -> pickingMediaMachine = true
            activeHost != null -> runAndClose { onOpenMediaStudio(activeHost.id) }
        }
    }

    Dialog(
        onDismissRequest = closeAll,
        properties = DialogProperties(
            dismissOnBackPress = true,
            dismissOnClickOutside = true,
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        // Keep the full-screen dismiss scrim as a sibling behind the popover card so TalkBack
        // never merges the non-interactive header or rows into a clickable backdrop node.
        Box(modifier = Modifier.fillMaxSize()) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = if (colors.isDark) 0.45f else 0.18f))
                    .semantics { contentDescription = "Close account menu" }
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                        role = Role.Button,
                        onClick = closeAll,
                    ),
            )
            Box(
                modifier = Modifier
                    .statusBarsPadding()
                    .navigationBarsPadding()
                    .padding(
                        top = GoatLayout.HeaderHeight + 4.dp,
                        start = 16.dp,
                        end = 16.dp,
                        bottom = 16.dp,
                    )
                    .widthIn(min = 260.dp, max = 310.dp),
            ) {
                val shape = RoundedCornerShape(GoatRadius.PairingCard)
                Surface(
                    shape = shape,
                    color = colors.card,
                    shadowElevation = 12.dp,
                    tonalElevation = 0.dp,
                    modifier = Modifier
                        .fillMaxWidth()
                        .border(GoatLayout.BorderWidth, colors.border, shape),
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .verticalScroll(rememberScrollState()),
                    ) {
                        // Header summary block
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp, vertical = 14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(40.dp)
                                    .clip(CircleShape)
                                    .background(colors.primary),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = initial,
                                    style = GoatType.Avatar,
                                    color = colors.onPrimary,
                                )
                            }
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = "GOAT",
                                    style = GoatType.SectionTitle,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = statusLine,
                                    style = GoatTokens.TabularNumericStyle,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }

                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.hairline)

                        if (pickingMediaMachine) {
                            Column(modifier = Modifier.padding(vertical = 4.dp)) {
                                AccountMenuActionRow(
                                    label = "Back",
                                    leadingIcon = {
                                        Icon(
                                            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
                                            contentDescription = null,
                                            tint = colors.icon,
                                            modifier = Modifier.size(20.dp),
                                        )
                                    },
                                    showChevron = false,
                                    onClick = { pickingMediaMachine = false },
                                )
                                hosts.forEach { host ->
                                    AccountMenuActionRow(
                                        label = host.name,
                                        leadingIcon = {
                                            Icon(
                                                imageVector = Icons.Outlined.Computer,
                                                contentDescription = null,
                                                tint = colors.icon,
                                                modifier = Modifier.size(19.dp),
                                            )
                                        },
                                        onClick = { runAndClose { onOpenMediaStudio(host.id) } },
                                    )
                                }
                            }
                        } else {
                            val groupZero = entries.filter { it.group == 0 }
                            val groupOne = entries.filter { it.group == 1 }

                            Column(modifier = Modifier.padding(vertical = 4.dp)) {
                                groupZero.forEach { entry ->
                                    AccountMenuEntryRow(
                                        entry = entry,
                                        onClick = {
                                            when (entry.id) {
                                                AccountMenuEntryId.ACCOUNT -> runAndClose(onOpenAccount)
                                                AccountMenuEntryId.PAIRED_HOSTS -> runAndClose(onOpenPairedHosts)
                                                AccountMenuEntryId.PULL_REQUESTS -> runAndClose(onOpenPullRequests)
                                                AccountMenuEntryId.MEDIA_STUDIO -> handleMediaStudioClick()
                                                AccountMenuEntryId.USAGE -> runAndClose(onOpenUsage)
                                                AccountMenuEntryId.SETTINGS -> runAndClose(onOpenSettings)
                                                AccountMenuEntryId.PAIR_MACHINE -> runAndClose(onOpenPairMachine)
                                            }
                                        },
                                    )
                                }
                            }

                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.hairline)

                            Column(modifier = Modifier.padding(vertical = 4.dp)) {
                                groupOne.forEach { entry ->
                                    AccountMenuEntryRow(
                                        entry = entry,
                                        onClick = {
                                            when (entry.id) {
                                                AccountMenuEntryId.SETTINGS -> runAndClose(onOpenSettings)
                                                AccountMenuEntryId.PAIR_MACHINE -> runAndClose(onOpenPairMachine)
                                                else -> Unit
                                            }
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AccountMenuEntryRow(
    entry: AccountMenuEntrySpec,
    onClick: () -> Unit,
) {
    when (entry.id) {
        AccountMenuEntryId.ACCOUNT -> AccountMenuVectorRow(entry, Icons.Outlined.AccountCircle, onClick)
        AccountMenuEntryId.PAIRED_HOSTS -> AccountMenuVectorRow(entry, Icons.Outlined.Computer, onClick)
        AccountMenuEntryId.PULL_REQUESTS -> AccountMenuDrawableRow(entry, R.drawable.ic_goat_pull_requests, onClick)
        AccountMenuEntryId.MEDIA_STUDIO -> AccountMenuVectorRow(entry, Icons.Outlined.PhotoLibrary, onClick)
        AccountMenuEntryId.USAGE -> AccountMenuDrawableRow(entry, R.drawable.ic_goat_usage, onClick)
        AccountMenuEntryId.SETTINGS -> AccountMenuDrawableRow(entry, R.drawable.ic_goat_settings, onClick)
        AccountMenuEntryId.PAIR_MACHINE -> AccountMenuVectorRow(entry, Icons.Outlined.QrCodeScanner, onClick)
    }
}

@Composable
private fun AccountMenuVectorRow(
    entry: AccountMenuEntrySpec,
    icon: ImageVector,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    AccountMenuActionRow(
        label = entry.label,
        badge = entry.badge,
        leadingIcon = {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = colors.icon,
                modifier = Modifier.size(19.dp),
            )
        },
        onClick = onClick,
    )
}

@Composable
private fun AccountMenuDrawableRow(
    entry: AccountMenuEntrySpec,
    @DrawableRes iconRes: Int,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    AccountMenuActionRow(
        label = entry.label,
        badge = entry.badge,
        leadingIcon = {
            Icon(
                painter = painterResource(iconRes),
                contentDescription = null,
                tint = colors.icon,
                modifier = Modifier.size(19.dp),
            )
        },
        onClick = onClick,
    )
}

@Composable
private fun AccountMenuActionRow(
    label: String,
    leadingIcon: @Composable () -> Unit,
    onClick: () -> Unit,
    badge: String? = null,
    showChevron: Boolean = true,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        leadingIcon()
        Text(
            text = label,
            style = GoatType.Body.copy(fontWeight = FontWeight.Medium, fontSize = 15.sp),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (!badge.isNullOrBlank()) {
            Text(
                text = badge,
                style = GoatTokens.TabularNumericStyle.copy(fontSize = 14.sp),
                color = colors.foregroundMuted,
            )
        }
        if (showChevron) {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.iconMuted,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}
