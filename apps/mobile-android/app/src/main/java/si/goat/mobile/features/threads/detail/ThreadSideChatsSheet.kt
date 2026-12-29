package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Archive
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ThreadSideChat
import si.goat.mobile.features.threads.ThreadSideChats

/**
 * Opaque Side Chats management sheet (`INV-06`, `PHIL-01`, `PHIL-02`), 1:1 mirror of iOS `ThreadSideChatsSheet.swift`:
 * - End-to-start swipe-to-archive (`보관`) + `48dp` trailing `⋯` menu (`끝내기/보관`, `삭제` + `GoatConfirmDialog`).
 * - Strictly real host RPCs (`setThreadArchived(true/false)`, `deleteThread`).
 * - Collapsed-by-default "보관된 사이드 채팅 (N)" disclosure at bottom with `다시 열기` (Reopen) and `삭제`.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadSideChatsSheet(
    sideChats: ThreadSideChats,
    onOpen: (ThreadSideChat) -> Unit,
    onStart: (() -> Unit)?,
    onClose: () -> Unit,
    canManage: Boolean = false,
    onArchive: (suspend (ThreadSideChat) -> String?)? = null,
    onUnarchive: (suspend (ThreadSideChat) -> String?)? = null,
    onDelete: (suspend (ThreadSideChat) -> String?)? = null,
) {
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = GoatTheme.colors.screen,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        ThreadSideChatsList(
            sideChats = sideChats,
            onOpen = onOpen,
            onStart = onStart,
            onClose = onClose,
            canManage = canManage,
            onArchive = onArchive,
            onUnarchive = onUnarchive,
            onDelete = onDelete,
        )
    }
}

@Composable
internal fun ThreadSideChatsList(
    sideChats: ThreadSideChats,
    onOpen: (ThreadSideChat) -> Unit,
    onStart: (() -> Unit)?,
    onClose: () -> Unit,
    canManage: Boolean = false,
    onArchive: (suspend (ThreadSideChat) -> String?)? = null,
    onUnarchive: (suspend (ThreadSideChat) -> String?)? = null,
    onDelete: (suspend (ThreadSideChat) -> String?)? = null,
    initialShowsArchived: Boolean = false,
) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    var showsArchived by remember { mutableStateOf(initialShowsArchived) }
    var pendingDelete by remember { mutableStateOf<ThreadSideChat?>(null) }
    var busyIds by remember { mutableStateOf<Set<String>>(emptySet()) }
    var actionError by remember { mutableStateOf<String?>(null) }

    val updateFailedFallback = stringResource(R.string.secondary_ux_side_chat_update_failed)
    fun runManageAction(chat: ThreadSideChat, op: suspend (ThreadSideChat) -> String?) {
        if (chat.thread.id in busyIds) return
        busyIds = busyIds + chat.thread.id
        actionError = null
        scope.launch {
            try {
                val err = op(chat)
                if (!err.isNullOrBlank()) actionError = err
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                actionError = error.message?.takeIf { it.isNotBlank() } ?: updateFailedFallback
            } finally {
                busyIds = busyIds - chat.thread.id
            }
        }
    }

    pendingDelete?.let { target ->
        GoatConfirmDialog(
            title = stringResource(R.string.secondary_ux_side_chat_delete_title),
            message = stringResource(R.string.secondary_ux_side_chat_delete_message, target.thread.title),
            confirmLabel = stringResource(R.string.secondary_ux_side_chat_delete),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                pendingDelete = null
                onDelete?.let { del -> runManageAction(target, del) }
            },
            onDismiss = { pendingDelete = null },
        )
    }

    Column(
        Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp)
            .padding(bottom = 16.dp)
            .navigationBarsPadding(),
    ) {
        Row(Modifier.padding(bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                stringResource(R.string.side_chats_title),
                style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            GoatHeaderCircleButton(
                icon = Icons.Rounded.KeyboardArrowDown,
                contentDescription = stringResource(R.string.secondary_ux_collapse_view),
                onClick = onClose,
            )
        }

        actionError?.let { error ->
            Text(
                text = error,
                fontSize = 12.sp,
                lineHeight = 16.sp,
                color = colors.danger,
                modifier = Modifier.padding(bottom = 8.dp),
            )
        }

        if (sideChats.chats.isEmpty()) {
            Text(
                text = stringResource(R.string.secondary_ux_side_chat_no_open),
                style = PendingNoteStyle,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(vertical = 10.dp),
            )
        } else {
            sideChats.chats.forEach { chat ->
                val isBusy = chat.thread.id in busyIds
                ActiveSideChatRow(
                    chat = chat,
                    isBusy = isBusy,
                    canManage = canManage,
                    onOpen = { onClose(); onOpen(chat) },
                    onArchive = onArchive?.let { op -> { runManageAction(chat, op) } },
                    onRequestDelete = onDelete?.let { { pendingDelete = chat } },
                )
                HorizontalDivider(thickness = GoatLayout.BorderWidth, color = colors.border)
            }
        }

        if (onStart != null) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatLayout.MinTouchTarget)
                    .clickable(role = Role.Button) { onClose(); onStart() }
                    .testTag("side_chat_new"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ThreadBannerIcon(Icons.Rounded.Add, colors.foreground)
                Text(
                    stringResource(R.string.side_chats_new),
                    style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
            }
        }

        if (sideChats.archivedChats.isNotEmpty()) {
            HorizontalDivider(thickness = GoatLayout.BorderWidth, color = colors.border)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatLayout.MinTouchTarget)
                    .clickable(role = Role.Button) { showsArchived = !showsArchived }
                    .testTag("side_chats_archived_disclosure"),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.secondary_ux_side_chat_archived_disclosure, sideChats.archivedChats.size),
                    fontSize = 13.sp,
                    lineHeight = 18.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = if (showsArchived) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (showsArchived) {
                sideChats.archivedChats.forEach { chat ->
                    val isBusy = chat.thread.id in busyIds
                    ArchivedSideChatRow(
                        chat = chat,
                        isBusy = isBusy,
                        canManage = canManage,
                        onOpen = { onClose(); onOpen(chat) },
                        onReopen = onUnarchive?.let { op -> { runManageAction(chat, op) } },
                        onRequestDelete = onDelete?.let { { pendingDelete = chat } },
                    )
                    HorizontalDivider(thickness = GoatLayout.BorderWidth, color = colors.border)
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ActiveSideChatRow(
    chat: ThreadSideChat,
    isBusy: Boolean,
    canManage: Boolean,
    onOpen: () -> Unit,
    onArchive: (() -> Unit)?,
    onRequestDelete: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    var menuExpanded by remember { mutableStateOf(false) }

    val rowContent: @Composable () -> Unit = {
        Row(
            Modifier
                .fillMaxWidth()
                .background(colors.screen)
                .heightIn(min = GoatLayout.MinTouchTarget)
                .clickable(enabled = !isBusy, role = Role.Button, onClick = onOpen)
                .padding(vertical = 8.dp)
                .testTag("side_chat_row"),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    chat.thread.title,
                    style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val answer = remember(chat.thread.lastMessagePreview) { chat.thread.answerLine() }
                if (answer.isNotEmpty()) {
                    Text(
                        answer,
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            chat.state.word()?.let {
                Text(it, style = PendingNoteStyle.copy(fontWeight = FontWeight.SemiBold), color = chat.state.color(), maxLines = 1)
            }
            if (canManage && (onArchive != null || onRequestDelete != null)) {
                Box {
                    IconButton(
                        onClick = { menuExpanded = true },
                        enabled = !isBusy,
                        modifier = Modifier.size(GoatLayout.MinTouchTarget).testTag("side_chat_row_menu_${chat.thread.id}"),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.MoreHoriz,
                            contentDescription = stringResource(R.string.secondary_ux_side_chat_more_actions),
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    val items = buildList {
                        if (onArchive != null) {
                            add(
                                GoatMenuAction(
                                    id = "archive",
                                    title = stringResource(R.string.secondary_ux_side_chat_archive_action),
                                    icon = Icons.Rounded.Archive,
                                    onClick = onArchive,
                                ),
                            )
                        }
                        if (onRequestDelete != null) {
                            add(
                                GoatMenuAction(
                                    id = "delete",
                                    title = stringResource(R.string.secondary_ux_side_chat_delete),
                                    icon = Icons.Rounded.DeleteOutline,
                                    destructive = true,
                                    onClick = onRequestDelete,
                                ),
                            )
                        }
                    }
                    GoatMenu(
                        expanded = menuExpanded,
                        onDismissRequest = { menuExpanded = false },
                        items = items,
                    )
                }
            } else {
                Icon(
                    Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }

    if (!canManage || onArchive == null) {
        rowContent()
        return
    }

    val dismissState = rememberSwipeToDismissBoxState(
        confirmValueChange = { value ->
            if (value == SwipeToDismissBoxValue.EndToStart && !isBusy) onArchive()
            false
        },
        positionalThreshold = { it * 0.45f },
    )
    SwipeToDismissBox(
        state = dismissState,
        enableDismissFromStartToEnd = false,
        enableDismissFromEndToStart = true,
        backgroundContent = {
            Box(
                modifier = Modifier.fillMaxSize().background(colors.groupedCard).padding(horizontal = 16.dp),
                contentAlignment = Alignment.CenterEnd,
            ) {
                Text(
                    text = stringResource(R.string.secondary_ux_side_chat_archive_swipe),
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                )
            }
        },
        content = { rowContent() },
    )
}

@Composable
private fun ArchivedSideChatRow(
    chat: ThreadSideChat,
    isBusy: Boolean,
    canManage: Boolean,
    onOpen: () -> Unit,
    onReopen: (() -> Unit)?,
    onRequestDelete: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = GoatLayout.MinTouchTarget)
            .clickable(enabled = !isBusy, role = Role.Button, onClick = onOpen)
            .padding(vertical = 8.dp)
            .testTag("side_chat_archived_row"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                chat.thread.title,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val answer = remember(chat.thread.lastMessagePreview) { chat.thread.answerLine() }
            if (answer.isNotEmpty()) {
                Text(
                    answer,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (canManage && onReopen != null) {
            Surface(
                onClick = onReopen,
                enabled = !isBusy,
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                modifier = Modifier
                    .heightIn(min = GoatLayout.MinTouchTarget)
                    .testTag("side_chat_reopen_${chat.thread.id}"),
            ) {
                Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 10.dp)) {
                    Text(
                        text = stringResource(R.string.secondary_ux_side_chat_reopen),
                        fontSize = 12.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.foreground,
                    )
                }
            }
        }
        if (canManage && onRequestDelete != null) {
            val deleteLabel = stringResource(R.string.secondary_ux_side_chat_delete)
            IconButton(
                onClick = onRequestDelete,
                enabled = !isBusy,
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .semantics { contentDescription = deleteLabel }
                    .testTag("side_chat_delete_${chat.thread.id}"),
            ) {
                Icon(
                    imageVector = Icons.Rounded.DeleteOutline,
                    contentDescription = null,
                    tint = colors.danger,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}
