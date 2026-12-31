package si.goat.mobile.features.bots.chat

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import android.graphics.BitmapFactory
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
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
import androidx.compose.foundation.layout.statusBarsPadding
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.features.bots.BotAvatarChoice
import si.goat.mobile.features.bots.BotFaceContractBridge
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.botAvatarChoice
import si.goat.mobile.features.bots.botAvatarColor
import si.goat.mobile.features.bots.readableBotAccent
import si.goat.mobile.features.bots.validateBotAvatarPath
import si.goat.mobile.features.media.studio.CachedDecodedMedia
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.botAvatarBitmapCacheKey
import si.goat.mobile.features.media.studio.decodeBoundedMediaBitmap
import si.goat.mobile.features.bots.face.BotFaceCues
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.tab.BotDrawnFace
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Renders a bot's real custom face/avatar matching RN `GoatBotFace.tsx` & `BotRosterAvatar.kt`:
 * 1. Host-stored custom avatar image (validated via Rust `validateBotAvatarPath`).
 * 2. Preset face shape with explicit or Rust-derived (`deriveBotFace(botId)`) member accent color.
 * 3. Custom emoji picture with WCAG luminance-aware ink.
 */
internal fun goatBotFaceEntry(
    botId: String?,
    botName: String,
    isMember: Boolean,
    avatar: String = "",
    avatarColor: String? = null,
    avatarImageUrl: String? = null,
    avatarCrop: String? = null,
): BotRosterEntry {
    val stableId = botId?.trim()?.takeIf { it.isNotEmpty() } ?: botName
    val trimmedAvatar = avatar.trim()
    val derived = if (isMember) BotFaceContractBridge.deriveBotFace(stableId) else null
    val resolvedAvatar = when {
        trimmedAvatar.isNotEmpty() -> trimmedAvatar
        !isMember -> "goat"
        else -> derived!!.shape
    }
    // A saved face has the ink the roster gives it (botAvatarColor). Only a bot without one gets its colour from its id.
    val savedColor = BotFaceContractBridge.isExplicitHexColor(avatarColor)
    val resolvedColor = when {
        !isMember -> null
        trimmedAvatar.isNotEmpty() -> savedColor
        else -> savedColor ?: derived!!.accentHex
    }
    return BotRosterEntry(
        id = stableId,
        name = botName,
        isMain = !isMember,
        avatar = resolvedAvatar,
        avatarColor = resolvedColor,
        avatarImageUrl = avatarImageUrl?.let(::validateBotAvatarPath),
        avatarCrop = avatarCrop,
    )
}

@Composable
internal fun GoatBotFaceMark(
    size: Dp,
    botName: String,
    isMember: Boolean,
    modifier: Modifier = Modifier,
    botId: String? = null,
    avatar: String = "",
    avatarColor: String? = null,
    avatarImageUrl: String? = null,
    avatarCrop: String? = null,
    loadAvatarImage: (suspend (String) -> ByteArray?)? = null,
    place: BotFacePlace = BotFacePlace.STILL,
    face: BotFaceInput = BotFaceInput(),
    cues: BotFaceCues? = null,
) {
    val colors = GoatTheme.colors
    val targetPx = with(LocalDensity.current) { size.roundToPx().coerceIn(64, 256) }
    val validAvatarUrl = remember(avatarImageUrl) { avatarImageUrl?.let(::validateBotAvatarPath) }
    val cacheKey = remember(validAvatarUrl, loadAvatarImage, targetPx) {
        if (validAvatarUrl != null && loadAvatarImage != null) {
            "${System.identityHashCode(loadAvatarImage)}:${botAvatarBitmapCacheKey(null, validAvatarUrl, targetPx)}"
        } else null
    }
    val cached = remember(cacheKey) {
        (cacheKey?.let { UnifiedMediaCache.getMemory(it) } as? CachedDecodedMedia.Raster)?.imageBitmap
    }
    val photo by produceState<ImageBitmap?>(cached, cacheKey, targetPx) {
        if (cached != null) { value = cached; return@produceState }
        value = null
        val url = validAvatarUrl ?: return@produceState
        val loader = loadAvatarImage ?: return@produceState
        val key = cacheKey ?: return@produceState
        value = withContext(Dispatchers.IO) {
            try {
                val bytes = loader(url) ?: return@withContext null
                val img = decodeBoundedMediaBitmap(bytes, targetWidthPx = targetPx)
                    ?: BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.let { bmp ->
                        si.goat.mobile.features.media.studio.CachedMediaBitmap(
                            bmp.asImageBitmap(),
                            si.goat.mobile.features.media.studio.safeBitmapByteCount(bmp),
                        )
                    } ?: return@withContext null
                UnifiedMediaCache.putMemory(key, CachedDecodedMedia.Raster(null, img.image, img.byteCount))
                img.image
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            }
        }
    }
    if (photo != null) {
        val clipShape = when (avatarCrop) {
            "square" -> RoundedCornerShape(maxOf(2.dp, size * 0.08f))
            "rounded" -> RoundedCornerShape(maxOf(4.dp, size * 0.24f))
            else -> CircleShape
        }
        Image(
            bitmap = photo!!,
            contentDescription = null,
            contentScale = ContentScale.Crop,
            modifier = modifier
                .size(size)
                .clip(clipShape)
                .testTag("bot-avatar-image"),
        )
        return
    }
    val entry = goatBotFaceEntry(
        botId = botId,
        botName = botName,
        isMember = isMember,
        avatar = avatar,
        avatarColor = avatarColor,
        avatarImageUrl = avatarImageUrl,
        avatarCrop = avatarCrop,
    )
    val accent = botAvatarColor(entry)?.let { readableBotAccent(Color(it), colors) }
    when (val choice = botAvatarChoice(entry)) {
        is BotAvatarChoice.Shape -> BotDrawnFace(
            choice.value, accent, size, entry.id,
            // It only stands in for the bot's photo, so it does not start to move.
            if (validAvatarUrl != null && loadAvatarImage != null) BotFacePlace.STILL else place,
            modifier, face, cues,
        )
        is BotAvatarChoice.Picture -> Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(accent ?: colors.groupedCard),
            contentAlignment = Alignment.Center,
        ) {
            val glyphs = choice.value.codePointCount(0, choice.value.length).coerceAtLeast(1)
            val ink = accent?.let { if (it.luminance() >= 0.179f) Color.Black else Color.White } ?: colors.foreground
            Text(
                text = choice.value,
                color = ink,
                fontSize = (size.value * minOf(0.5f, 0.72f / glyphs)).sp,
                maxLines = 1,
            )
        }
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
    loadAvatarImage: suspend (String) -> ByteArray? = remember(viewModel) { { url -> viewModel.loadAvatarImage(url) } },
    onDismiss: () -> Unit,
    onEditBot: (() -> Unit)? = null,
    onNewRoutine: (() -> Unit)? = null,
    onCustomize: (() -> Unit)? = null,
    onRoutineEdit: (() -> Unit)? = null,
    onPairComputer: (() -> Unit)? = null,
    onManageComputers: (() -> Unit)? = null,
    onOpenChannels: (() -> Unit)? = null,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean = { _, _ -> false },
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
    onOpenArtifact: ((artifactId: String, version: Int?) -> Unit)? = null,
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
        // On the sheet itself, not on its content: a tall sheet ends below the clock, a short one gets no empty space.
        modifier = Modifier.statusBarsPadding().clearFocusOnOutsideTouch(),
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
                        GoatBotFaceMark(
                            size = 64.dp,
                            botName = botName,
                            isMember = isMember,
                            botId = snapshot?.botId,
                            avatar = snapshot?.avatar.orEmpty(),
                            avatarColor = snapshot?.avatarColor,
                            avatarImageUrl = snapshot?.avatarImageUrl,
                            avatarCrop = snapshot?.avatarCrop,
                            loadAvatarImage = loadAvatarImage,
                            place = BotFacePlace.HERO,
                            face = rememberFaceInput(state),
                        )
                        Text(
                            text = botName,
                            style = MaterialTheme.typography.titleLarge,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        val roleText = if (isMember) {
                            stringResource(R.string.bot_roster_member)
                        } else {
                            stringResource(R.string.bot_roster_main)
                        }
                        val machineSubtitle = snapshot?.machineName?.takeIf { it.isNotBlank() }
                        Text(
                            text = if (machineSubtitle != null) "$roleText · $machineSubtitle" else roleText,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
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
                                onManageComputers = onManageComputers,
                                onOpenChannels = onOpenChannels,
                                onOpenLibrary = { viewModel.selectHomeTab(GoatBotHomeTab.LIBRARY) },
                                canOpenThread = canOpenThread,
                                onOpenThread = onOpenThread,
                            )
                        }
                        GoatBotHomeTab.LIBRARY -> {
                            GoatBotLibraryTabBody(
                                state = state,
                                snapshot = snapshot,
                                botName = botName,
                                viewModel = viewModel,
                                onOpenArtifact = onOpenArtifact,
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
            confirmButton = { TextButton(onClick = viewModel::dismissActionError) { Text(stringResource(R.string.a8_composer_ok)) } },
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
                text = stringResource(R.string.fleet_close),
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
                    contentDescription = stringResource(R.string.bot_home_edit_bot),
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
                        text = when (tab) {
                            GoatBotHomeTab.HOME -> stringResource(R.string.bot_home_tab_home)
                            GoatBotHomeTab.LIBRARY -> stringResource(R.string.bot_home_tab_library)
                        },
                        style = MaterialTheme.typography.labelLarge,
                        color = if (isSelected) colors.foreground else colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/** RN `mobileBotLibraryItems` (`mobileBotLibraryItems.tsx:38-73`, `MobileBotLibrary.tsx`, `MobileBotMemory.tsx`) + iOS `GoatBotHomeFilesView.swift` (`S2-P1-8`). */
@Composable
private fun GoatBotLibraryTabBody(
    state: GoatBotFullUiState,
    snapshot: GoatBotFullSnapshot?,
    botName: String,
    viewModel: GoatBotFullViewModel,
    onOpenArtifact: ((artifactId: String, version: Int?) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val connected = snapshot?.isOnline == true
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        GoatBotHomeFilesSection(
            state = state,
            botName = botName,
            viewModel = viewModel,
            onOpenArtifact = onOpenArtifact,
        )

        Text(
            text = stringResource(R.string.library_rn_2f890e1e55af5ae5),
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
                        text = stringResource(R.string.bot_library_notes_offline, botName),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    snapshot.notesSupported.not() -> Text(
                        text = stringResource(R.string.library_rn_825e89138d612163),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    snapshot.memoryNotes.isEmpty() -> {
                        Text(
                            text = stringResource(R.string.library_rn_540a4e91346c1781),
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = stringResource(R.string.bot_library_notes_empty_detail, botName),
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
