package si.goat.mobile.features.goatbotfull

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Monochrome GOAT head mark translated from `GOAT_BOT_HEAD_PATH` (`viewBox 2 2 20 20`) and
 * iOS `GoatBrandGlyph.swift:10-77`. Member bots render their crisp initial inside a neutral circle.
 */
@Composable
internal fun GoatBotFaceMark(
    size: Dp,
    botName: String,
    isMember: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    if (isMember) {
        val initial = botName.trim().firstOrNull()?.uppercaseChar()?.toString() ?: "G"
        Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(colors.primary),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = initial,
                style = if (size >= 48.dp) MaterialTheme.typography.titleLarge else MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
                color = colors.onPrimary,
            )
        }
        return
    }
    val ink = colors.foreground
    val eye = colors.card
    Canvas(modifier = modifier.size(size)) {
        val scale = minOf(this.size.width, this.size.height) / 20f
        val xOff = (this.size.width - 20f * scale) / 2f
        val yOff = (this.size.height - 20f * scale) / 2f
        fun px(x: Float) = xOff + (x - 2f) * scale
        fun py(y: Float) = yOff + (y - 2f) * scale

        val head = Path().apply {
            addOval(
                Rect(
                    left = px(5.5f),
                    top = py(5.9f),
                    right = px(18.5f),
                    bottom = py(20.1f),
                ),
            )
            // Left ear
            moveTo(px(6.2f), py(10.4f))
            cubicTo(px(5.7f), py(11.2f), px(4.9f), py(12.1f), px(4.0f), py(12.4f))
            cubicTo(px(3.5f), py(12.55f), px(2.95f), py(12.4f), px(2.75f), py(11.9f))
            cubicTo(px(2.55f), py(11.4f), px(2.75f), py(10.6f), px(3.1f), py(10.0f))
            cubicTo(px(3.7f), py(9.0f), px(4.9f), py(8.1f), px(6.0f), py(7.6f))
            cubicTo(px(6.8f), py(7.25f), px(7.6f), py(7.05f), px(8.6f), py(7.1f))
            close()
            // Right ear
            moveTo(px(15.4f), py(7.1f))
            cubicTo(px(16.4f), py(7.05f), px(17.2f), py(7.25f), px(18.0f), py(7.6f))
            cubicTo(px(19.1f), py(8.1f), px(20.3f), py(9.0f), px(20.9f), py(10.0f))
            cubicTo(px(21.25f), py(10.6f), px(21.45f), py(11.4f), px(21.25f), py(11.9f))
            cubicTo(px(21.05f), py(12.4f), px(20.5f), py(12.55f), px(20.0f), py(12.4f))
            cubicTo(px(19.1f), py(12.1f), px(18.3f), py(11.2f), px(17.8f), py(10.4f))
            close()
            // Left horn
            moveTo(px(8.3f), py(7.8f))
            cubicTo(px(8.1f), py(6.2f), px(8.3f), py(4.7f), px(9.0f), py(3.6f))
            cubicTo(px(9.8f), py(4.5f), px(10.5f), py(5.6f), px(10.9f), py(6.9f))
            close()
            // Right horn
            moveTo(px(13.1f), py(6.9f))
            cubicTo(px(13.5f), py(5.6f), px(14.2f), py(4.5f), px(15.0f), py(3.6f))
            cubicTo(px(15.7f), py(4.7f), px(15.9f), py(6.2f), px(15.7f), py(7.8f))
            close()
        }
        drawPath(path = head, color = ink)

        val eyeW = maxOf(1.5f * scale / 1.5f, this.size.width * 0.1f)
        val eyeH = maxOf(3f * scale / 1.5f, this.size.height * 0.2f)
        val gap = this.size.width * 0.14f
        val centerX = this.size.width / 2f
        val topY = (this.size.height - eyeH) / 2f + this.size.height * 0.08f
        val radius = CornerRadius(eyeW / 2f, eyeW / 2f)
        drawRoundRect(
            color = eye,
            topLeft = Offset(centerX - gap / 2f - eyeW, topY),
            size = Size(eyeW, eyeH),
            cornerRadius = radius,
        )
        drawRoundRect(
            color = eye,
            topLeft = Offset(centerX + gap / 2f, topY),
            size = Size(eyeW, eyeH),
            cornerRadius = radius,
        )
    }
}

/**
 * Bot Home modal bottom sheet matching RN `MobileBotWork.tsx:286,863-897` and
 * `mobileBotHomeControls.tsx:35-158` with Recessed Precision / iOS trunk sheet styling:
 * `Close`, `Home | Library` segmented capsule, optional `Edit bot` (only when destination exists),
 * `Home` tab hosting the Routines list (`GoatBotRoutinesBodyContent`), and `Library` tab
 * hosting saved Files and Memory notes.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun GoatBotHomeSheet(
    state: GoatBotFullUiState,
    botName: String,
    viewModel: GoatBotFullViewModel,
    onDismiss: () -> Unit,
    onEditBot: (() -> Unit)? = null,
    onNewRoutine: (() -> Unit)? = null,
    onCustomize: (() -> Unit)? = null,
    onRoutineEdit: (() -> Unit)? = null,
    onPairComputer: (() -> Unit)? = null,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean = { _, _ -> false },
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val snapshot = state.snapshot
    val isMember = snapshot?.isMember == true
    val peekTask = state.peekTask()

    ModalBottomSheet(
        onDismissRequest = {
            if (peekTask != null) viewModel.closeTaskPeek() else onDismiss()
        },
        sheetState = sheetState,
        containerColor = colors.screen,
        contentColor = colors.foreground,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        dragHandle = {
            Box(
                modifier = Modifier
                    .padding(top = 10.dp, bottom = 4.dp)
                    .size(width = 36.dp, height = 4.dp)
                    .clip(CircleShape)
                    .background(colors.border),
            )
        },
    ) {
        BackHandler(enabled = peekTask != null) {
            viewModel.closeTaskPeek()
        }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp),
        ) {
            if (peekTask != null) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState()),
                ) {
                    GoatBotTaskPeekOverlay(
                        task = peekTask,
                        peek = state.peekData,
                        loading = state.peekLoading,
                        failed = state.peekFailed,
                        canOpenThread = canOpenThread,
                        onOpenThread = onOpenThread,
                        onBack = viewModel::closeTaskPeek,
                    )
                }
            } else {
                GoatBotHomeSheetHeader(
                    selectedTab = state.homeTab,
                    onSelectTab = viewModel::selectHomeTab,
                    onClose = onDismiss,
                    onEditBot = onEditBot,
                )
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(top = 12.dp, bottom = 24.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                ) {
                    // MobileBotWorkIdentity (`MobileBotWork.tsx:468-485`)
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        GoatBotFaceMark(size = 64.dp, botName = botName, isMember = isMember)
                        Text(
                            text = botName,
                            style = MaterialTheme.typography.titleLarge,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }

                    when (state.homeTab) {
                        GoatBotHomeTab.HOME -> {
                            GoatBotHomeTabBody(
                                state = state,
                                botName = botName,
                                viewModel = viewModel,
                                onCloseToChat = onDismiss,
                                onRoutineEdit = onRoutineEdit,
                                onNewRoutine = onNewRoutine,
                                onCustomize = onCustomize,
                                onPairComputer = onPairComputer,
                                canOpenThread = canOpenThread,
                                onOpenThread = onOpenThread,
                            )
                        }
                        GoatBotHomeTab.LIBRARY -> {
                            GoatBotLibraryTabBody(
                                snapshot = snapshot,
                                botName = botName,
                            )
                        }
                    }
                }
            }
        }
    }
    // Composed after the sheet so its window stacks above the sheet's window.
    state.homeSheetAlert()?.let { message ->
        AlertDialog(
            onDismissRequest = viewModel::dismissActionError,
            text = { Text(message) },
            confirmButton = { TextButton(onClick = viewModel::dismissActionError) { Text("OK") } },
            containerColor = colors.card,
        )
    }
}

@Composable
private fun GoatBotHomeSheetHeader(
    selectedTab: GoatBotHomeTab,
    onSelectTab: (GoatBotHomeTab) -> Unit,
    onClose: () -> Unit,
    onEditBot: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        TextButton(
            onClick = onClose,
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        ) {
            Text(
                text = "Close",
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
            )
        }
        Spacer(modifier = Modifier.weight(1f))
        GoatBotHomeSegmentedControl(
            selected = selectedTab,
            onSelect = onSelectTab,
        )
        Spacer(modifier = Modifier.weight(1f))
        if (onEditBot != null) {
            IconButton(
                onClick = onEditBot,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Edit,
                    contentDescription = "Edit bot",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(20.dp),
                )
            }
        } else {
            Spacer(modifier = Modifier.width(GoatTokens.MinTouchTarget))
        }
    }
}

/** RN `MobileBotSegmented` (`mobileBotHomeControls.tsx:35-98`): neutral capsule track + raised pill. */
@Composable
private fun GoatBotHomeSegmentedControl(
    selected: GoatBotHomeTab,
    onSelect: (GoatBotHomeTab) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(50),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Row(
            modifier = Modifier.padding(3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatBotHomeTab.entries.forEach { tab ->
                val isSelected = tab == selected
                Box(
                    modifier = Modifier
                        .heightIn(min = 34.dp)
                        .clip(RoundedCornerShape(50))
                        .background(if (isSelected) colors.card else colors.groupedCard)
                        .clickable(role = Role.Tab) { onSelect(tab) }
                        .semantics { this.selected = isSelected }
                        .padding(horizontal = 16.dp, vertical = 6.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = tab.label,
                        style = MaterialTheme.typography.labelLarge,
                        color = if (isSelected) colors.foreground else colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/** RN `mobileBotLibraryItems` (`mobileBotLibraryItems.tsx:38-73`, `MobileBotLibrary.tsx`, `MobileBotMemory.tsx`). */
@Composable
private fun GoatBotLibraryTabBody(
    snapshot: GoatBotFullSnapshot?,
    botName: String,
) {
    val colors = GoatTheme.colors
    val connected = snapshot?.isOnline == true
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            text = "Files",
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
        )
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when {
                    !connected -> Text(
                        text = "Files are unavailable while $botName is offline.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    snapshot.librarySupported.not() -> Text(
                        text = "Files need a newer GOAT server.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    snapshot.libraryFiles.isEmpty() -> {
                        Text(
                            text = "No files yet",
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = "Files $botName saves will appear here.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = "Files every bot saved on this computer. They aren't kept apart per bot.",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    else -> {
                        snapshot.libraryFiles.forEachIndexed { index, file ->
                            if (index > 0) {
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(vertical = 4.dp)
                                    .semantics { contentDescription = file.fileName },
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Icon(
                                    imageVector = if (file.isMedia) Icons.Outlined.Image else Icons.Outlined.Description,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = file.fileName,
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = colors.foreground,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    val meta = listOf(file.folderLabel, file.sizeLabel)
                                        .filter { it.isNotBlank() }
                                        .joinToString(" · ")
                                    Text(
                                        text = meta,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.foregroundMuted,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        Text(
            text = "Memory",
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
        )
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when {
                    !connected -> Text(
                        text = "Notes are unavailable while $botName is offline.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    snapshot.notesSupported.not() -> Text(
                        text = "Notes need a newer GOAT server.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    snapshot.memoryNotes.isEmpty() -> {
                        Text(
                            text = "No notes yet",
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = "Ask $botName to remember a standing rule.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                    else -> {
                        snapshot.memoryNotes.forEachIndexed { index, note ->
                            if (index > 0) {
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            }
                            Column(
                                modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = note.dateLabel,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                                Text(
                                    text = note.text,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foreground,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}
