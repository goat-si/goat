package si.goat.mobile.features.threads.list

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Drafts
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatDashedFooterButton
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.chat.GoatBotFaceMark
import si.goat.mobile.designsystem.l10n.appCopy

/** The icon's own margin leaves a chevron of about RN's 10. */
private const val FOLD_CHEVRON_DP = 14

/** RN's fold chevron: it points right and turns down when the fold opens (`ThreadListBotsFold.tsx:49-51`). */
@Composable
internal fun ThreadsFoldChevron(expanded: Boolean, modifier: Modifier = Modifier) {
    Icon(
        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
        contentDescription = null,
        tint = GoatTheme.colors.foregroundMuted,
        modifier = modifier.size(FOLD_CHEVRON_DP.dp).rotate(if (expanded) 90f else 0f),
    )
}

@Composable
private fun FoldDot(color: Color) = Box(Modifier.size(6.dp).background(color, CircleShape))

/** The `Bots · N running` line above Priority, with a dot per run (RN `ThreadListBotsFold.tsx:38-57`). */
@Composable
internal fun ThreadListV2BotsFoldHeader(
    entry: ThreadListV2Entry.BotsFoldHeader,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val a11y = stringResource(R.string.threads_bots_running_a11y, entry.count)
    val stateDesc = stringResource(if (entry.expanded) R.string.settings_suite_expanded else R.string.settings_suite_collapsed)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onToggle)
            .semantics(mergeDescendants = true) {
                contentDescription = a11y
                stateDescription = stateDesc
            }
            .padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        ThreadsFoldChevron(entry.expanded)
        Text(
            text = stringResource(R.string.threads_bots_running, entry.count),
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundTertiary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        entry.runningThreadKeys.forEach { _ -> FoldDot(colors.statusOnline) }
    }
}

/** A row of the open bots fold: the bot's face, the thread, and the bot and machine (RN `ThreadListBotsFold.tsx:62-96`). */
@Composable
internal fun ThreadListV2BotsFoldRow(
    entry: ThreadListV2Entry.BotsFoldRow,
    onOpenThread: () -> Unit,
    modifier: Modifier = Modifier,
    loadAvatarImage: (suspend (String) -> ByteArray?)? = null,
) {
    val colors = GoatTheme.colors
    val bot = entry.bot
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onOpenThread)
            .padding(horizontal = 20.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        GoatBotFaceMark(
            size = 20.dp,
            botName = entry.botName,
            isMember = bot?.isMain == false,
            botId = bot?.id,
            avatar = bot?.avatar.orEmpty(),
            avatarColor = bot?.avatarColor,
            avatarImageUrl = bot?.avatarImageUrl,
            avatarCrop = bot?.avatarCrop,
            loadAvatarImage = loadAvatarImage,
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = entry.thread.title.ifBlank { stringResource(R.string.threads_untitled) },
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = listOfNotNull(entry.botName, entry.machineLabel?.takeIf { it.isNotBlank() }).joinToString(" · "),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundTertiary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * Priority section header with count and overflow menu (Mark all as read, Clear read threads)
 * matching RN `ThreadListV2PriorityHeader`
 * (`features/threads/thread-list-v2-priority-header.tsx:27-125`).
 *
 * When [entry.hasPrioritySeam] is false (unbound client), the menu button is hidden rather than
 * showing controls whose actions cannot run.
 */
@Composable
internal fun ThreadListV2PriorityHeader(
    entry: ThreadListV2Entry.PriorityHeader,
    onMarkAllRead: () -> Unit,
    onClearRead: () -> Unit,
    view: ThreadsViewChoices? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var menuExpanded by remember { mutableStateOf(false) }

    GoatListSectionHeader(
        label = stringResource(R.string.threads_section_priority_count, entry.count),
        modifier = modifier,
        trailing = if (entry.hasPrioritySeam) {
            {
                // The button keeps its touch size without making the header taller than its text (RN `-my-2.5`).
                Box(Modifier.height(18.dp), contentAlignment = Alignment.Center) {
                    IconButton(
                        onClick = { menuExpanded = true },
                        modifier = Modifier.requiredSize(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.MoreHoriz,
                            contentDescription = stringResource(R.string.threads_priority_actions),
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    DropdownMenu(
                        expanded = menuExpanded,
                        onDismissRequest = { menuExpanded = false },
                        containerColor = colors.card,
                    ) {
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.threads_priority_mark_all_read), color = colors.foreground) },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.Drafts,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            enabled = entry.canMarkAllRead,
                            onClick = {
                                menuExpanded = false
                                onMarkAllRead()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.threads_priority_clear_read), color = colors.foreground) },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.Check,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            enabled = entry.canClearRead,
                            onClick = {
                                menuExpanded = false
                                onClearRead()
                            },
                        )
                        if (view != null) {
                            HorizontalDivider(color = colors.border)
                            ThreadsViewMenuItems(view) { menuExpanded = false }
                        }
                    }
                }
            }
        } else {
            null
        },
    )
}

/**
 * Collapsible shelf header (`Working`, `Snoozed`, `Settled`) matching RN `ThreadListV2ShelfHeader`
 * (`features/threads/thread-list-v2-shelf-header.tsx:20-67`).
 */
@Composable
internal fun ThreadListV2ShelfHeader(
    entry: ThreadListV2Entry.ShelfHeader,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val localizedKind = when (entry.kind) {
        ThreadListV2ShelfKind.WORKING -> stringResource(R.string.threads_section_working)
        ThreadListV2ShelfKind.SNOOZED -> stringResource(R.string.threads_section_snoozed)
        ThreadListV2ShelfKind.SETTLED -> stringResource(R.string.threads_section_threads)
    }
    val ko = rememberGroupsKorean()
    if (entry.kind == ThreadListV2ShelfKind.SETTLED) {
        val count = countLabel(entry.count, entry.isAtLeast)
        GoatListSectionHeader(
            label = "$localizedKind $count",
            modifier = modifier,
            expanded = entry.expanded,
            disabled = entry.disabled,
            accessibilityLabel = stringResource(R.string.threads_shelf_label, count),
            accessibilityHint = stringResource(if (entry.expanded) R.string.threads_shelf_close else R.string.threads_shelf_open),
            onToggle = onToggle,
        )
        return
    }
    val kindName = entry.kind.label.lowercase()
    val noun = if (entry.count == 1) "thread" else "threads"
    GoatListSectionHeader(
        label = if (entry.expanded) localizedKind else "$localizedKind (${entry.count})",
        modifier = modifier,
        snoozedTone = entry.kind == ThreadListV2ShelfKind.SNOOZED,
        expanded = entry.expanded,
        disabled = entry.disabled,
        accessibilityLabel = if (ko) "$localizedKind 스레드 ${entry.count}개" else "${entry.count} $kindName $noun",
        accessibilityHint = when {
            ko -> if (entry.expanded) "$localizedKind 스레드 접기" else "$localizedKind 스레드 펼치기"
            entry.expanded -> tr("Collapses the $kindName threads.")
            else -> tr("Expands the $kindName threads.")
        },
        onToggle = onToggle,
    )
}

/**
 * List paging footer matching RN `ThreadListV2ShowMoreRow`
 * (`features/threads/thread-list-v2-group-rows.tsx:117-150`, `HomeScreen.tsx:1068-1072`).
 */
@Composable
internal fun ThreadListV2ShowMoreFooter(
    paging: ThreadListV2PagingState,
    onLoadMore: () -> Unit,
    onShowLess: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    if (!paging.isVisible) return
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 6.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (paging.canLoadMore) {
            GoatDashedFooterButton(
                label = when {
                    paging.isLoading -> tr("Loading")
                    paging.isFailed -> tr("Load failed · Retry")
                    paging.isSearchScope -> tr("Show more")
                    else -> stringResource(R.string.threads_show_more, paging.step)
                },
                trailing = paging.left?.let { stringResource(R.string.threads_left, countLabel(it, paging.isAtLeast)) },
                busy = paging.isLoading,
                onClick = onLoadMore,
            )
        }
        if (paging.canShowLess) {
            GoatDashedFooterButton(
                label = tr("Show less"),
                onClick = onShowLess,
            )
        }
    }
}

/** A number that can still grow says so with a plus. */
internal fun countLabel(count: Int, isAtLeast: Boolean): String = if (isAtLeast) "$count+" else count.toString()
