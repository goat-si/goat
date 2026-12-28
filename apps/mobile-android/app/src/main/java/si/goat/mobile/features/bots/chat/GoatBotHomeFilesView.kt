package si.goat.mobile.features.bots.chat

import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.AudioFile
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.Language
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.VideoFile
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.BotLibraryContent
import si.goat.mobile.features.library.memory.shareBotLibraryFile
import si.goat.mobile.features.media.studio.decodeBoundedMediaBitmap
import si.goat.mobile.features.media.viewer.ZoomableImagePreview
import java.util.Locale

/**
 * Bot Home Files section aligned with iOS `GoatBotHomeFilesView.swift` (`S2-P1-8`):
 * - Real `list_bot_artifacts` / hydrated `artifact_list` + `artifact_get` files
 * - Search bar + All / Media / Files segmented pills
 * - Today / This week / Older date period groups + real file sizes & type icons
 * - `Show more (N)` pagination and tap-to-preview sheet
 */
@Composable
internal fun GoatBotHomeFilesSection(
    state: GoatBotFullUiState,
    botName: String,
    viewModel: GoatBotFullViewModel,
    onOpenArtifact: ((artifactId: String, version: Int?) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val config = LocalConfiguration.current
    val locale = if (config.locales.size() > 0) config.locales[0] else Locale.getDefault()
    val isKo = locale.language.equals("ko", ignoreCase = true)
    val snapshot = state.snapshot
    val connected = snapshot?.isOnline == true
    val effectiveFiles = if (state.botFilesPhase == GoatBotFilesLoadPhase.LOADED) {
        state.botFiles
    } else {
        snapshot?.libraryFiles.orEmpty()
    }
    val supported = if (state.botFilesPhase == GoatBotFilesLoadPhase.LOADED) {
        state.botFilesSupported
    } else {
        snapshot?.librarySupported != false
    }
    val truncated = if (state.botFilesPhase == GoatBotFilesLoadPhase.LOADED) {
        state.botFilesTruncated
    } else {
        snapshot?.libraryTruncated == true
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("goat-bot-home-files"),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            text = if (isKo) "파일" else "Files",
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier.semantics { heading() },
        )

        when {
            !connected -> {
                Text(
                    text = if (isKo) "${botName}이(가) 오프라인이라 파일을 볼 수 없습니다." else "Files are unavailable while $botName is offline.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            !supported -> {
                Text(
                    text = if (isKo) "파일 기능은 최신 GOAT 서버가 필요합니다." else "Files need a newer GOAT server.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            state.botFilesPhase == GoatBotFilesLoadPhase.LOADING && effectiveFiles.isEmpty() -> {
                Row(
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(16.dp),
                        color = colors.foregroundMuted,
                        strokeWidth = 2.dp,
                    )
                    Text(
                        text = if (isKo) "파일 불러오는 중…" else "Loading files…",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            state.botFilesPhase == GoatBotFilesLoadPhase.FAILED && effectiveFiles.isEmpty() -> {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        text = state.botFilesError ?: if (isKo) "파일을 불러오지 못했습니다." else "Couldn't load files.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.danger,
                    )
                    TextButton(
                        onClick = { viewModel.loadBotFiles(force = true) },
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = if (isKo) "다시 시도" else "Try again",
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                        )
                    }
                }
            }
            effectiveFiles.isEmpty() -> {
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
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = if (isKo) "아직 파일이 없습니다" else "No files yet",
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = if (isKo) "${botName}이(가) 저장한 파일이 여기에 표시됩니다." else "Files $botName saves will appear here.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = filesScopeCopy(isKo),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            else -> {
                BotFilesSearchBar(
                    query = state.botFilesSearchQuery,
                    isKo = isKo,
                    onQueryChange = viewModel::updateBotFilesSearchQuery,
                )
                BotFilesFilterPills(
                    selected = state.botFilesFilter,
                    locale = locale,
                    onSelect = viewModel::selectBotFilesFilter,
                )
                Text(
                    text = filesScopeCopy(isKo),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                if (truncated) {
                    Text(
                        text = if (isKo) "최신 파일 ${effectiveFiles.size}개만 표시됩니다." else "Showing the newest ${effectiveFiles.size} files only. Older files aren't listed.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                val matching = remember(effectiveFiles, state.botFilesFilter, state.botFilesSearchQuery) {
                    GoatBotFilesFormatting.filter(effectiveFiles, state.botFilesFilter, state.botFilesSearchQuery)
                }
                if (matching.isEmpty()) {
                    val trimmed = state.botFilesSearchQuery.trim()
                    Text(
                        text = when {
                            trimmed.isEmpty() -> if (isKo) "이 유형의 파일이 아직 없습니다." else "No files of this kind yet."
                            isKo -> "“$trimmed”와 일치하는 파일이 없습니다."
                            else -> "No files match “$trimmed”."
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(vertical = 6.dp),
                    )
                } else {
                    val page = remember(matching, state.nowMillis, state.botFilesVisibleLimit) {
                        GoatBotFilesFormatting.groupByPeriod(
                            files = matching,
                            nowMillis = state.nowMillis.takeIf { it > 0L } ?: System.currentTimeMillis(),
                            limit = state.botFilesVisibleLimit,
                        )
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        page.groups.forEach { group ->
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(
                                    text = group.period.label(locale),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.foregroundMuted,
                                    modifier = Modifier
                                        .padding(horizontal = 4.dp)
                                        .semantics { heading() },
                                )
                                Surface(
                                    modifier = Modifier.fillMaxWidth(),
                                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                                    color = colors.groupedCard,
                                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                    tonalElevation = 0.dp,
                                    shadowElevation = 0.dp,
                                ) {
                                    Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp)) {
                                        group.files.forEachIndexed { idx, file ->
                                            if (idx > 0) {
                                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                                            }
                                            BotFileRow(
                                                file = file,
                                                locale = locale,
                                                onClick = { viewModel.openBotFilePreview(file) },
                                            )
                                        }
                                    }
                                }
                            }
                        }
                        if (page.hiddenCount > 0) {
                            Surface(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .clickable(role = Role.Button, onClick = viewModel::showMoreBotFiles),
                                shape = RoundedCornerShape(12.dp),
                                color = colors.groupedCard,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                tonalElevation = 0.dp,
                                shadowElevation = 0.dp,
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Text(
                                        text = if (isKo) "더 보기 (${page.hiddenCount})" else "Show more (${page.hiddenCount})",
                                        style = MaterialTheme.typography.labelLarge,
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

    state.presentedFilePreview?.let { previewState ->
        GoatBotFilePreviewSheet(
            state = previewState,
            locale = locale,
            onDismiss = viewModel::closeBotFilePreview,
            onRetry = viewModel::retryBotFilePreview,
            onOpenArtifact = previewState.file.artifactId?.takeIf { it.isNotBlank() }?.let { artId ->
                onOpenArtifact?.let { opener ->
                    {
                        viewModel.closeBotFilePreview()
                        opener(artId, previewState.file.latestVersion)
                    }
                }
            },
        )
    }
}

private fun filesScopeCopy(isKo: Boolean): String =
    if (isKo) "이 컴퓨터의 모든 봇이 저장한 파일입니다."
    else "Files every bot saved on this computer. They aren't kept apart per bot."

@Composable
private fun BotFilesSearchBar(
    query: String,
    isKo: Boolean,
    onQueryChange: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val placeholder = if (isKo) "파일 검색" else "Search files"
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(12.dp))
            .background(colors.groupedCard)
            .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(12.dp))
            .padding(start = 12.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.Search,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(18.dp),
        )
        Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
            if (query.isEmpty()) {
                Text(
                    text = placeholder,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            BasicTextField(
                value = query,
                onValueChange = onQueryChange,
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyMedium.copy(color = colors.foreground),
                cursorBrush = SolidColor(colors.foreground),
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("goat-bot-files-search")
                    .semantics { contentDescription = placeholder },
            )
        }
        if (query.isNotEmpty()) {
            IconButton(
                onClick = { onQueryChange("") },
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = if (isKo) "검색 지우기" else "Clear search",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun BotFilesFilterPills(
    selected: GoatBotFilesFilter,
    locale: Locale,
    onSelect: (GoatBotFilesFilter) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        GoatBotFilesFilter.entries.forEach { pill ->
            val isSelected = pill == selected
            Surface(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(CircleShape)
                    .clickable(role = Role.Tab) { onSelect(pill) }
                    .semantics { this.selected = isSelected },
                shape = CircleShape,
                color = if (isSelected) colors.primary else colors.groupedCard,
                border = if (isSelected) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)) {
                    Text(
                        text = pill.label(locale),
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                        color = if (isSelected) colors.onPrimary else colors.foreground,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

@Composable
private fun BotFileRow(
    file: GoatBotLibraryFile,
    locale: Locale,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val kind = file.fileKind
    val meta = listOf(file.folderLabel, kind.label(locale), file.sizeLabel)
        .filter { it.isNotBlank() }
        .joinToString(" · ")
    val a11y = if (file.sizeLabel.isNotBlank()) "Open ${file.fileName}, ${file.sizeLabel}" else "Open ${file.fileName}"
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = a11y }
            .padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            imageVector = fileKindIcon(kind),
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(18.dp),
        )
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = file.fileName,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (meta.isNotBlank()) {
                Text(
                    text = meta,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Icon(
            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(16.dp),
        )
    }
}

private fun fileKindIcon(kind: GoatBotFileKind): ImageVector = when (kind) {
    GoatBotFileKind.IMAGE -> Icons.Outlined.Image
    GoatBotFileKind.VIDEO -> Icons.Outlined.VideoFile
    GoatBotFileKind.AUDIO -> Icons.Outlined.AudioFile
    GoatBotFileKind.CODE -> Icons.Outlined.Code
    GoatBotFileKind.HTML -> Icons.Outlined.Language
    GoatBotFileKind.MARKDOWN, GoatBotFileKind.DOCUMENT, GoatBotFileKind.FILE -> Icons.Outlined.Description
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun GoatBotFilePreviewSheet(
    state: GoatBotPresentedFilePreview,
    locale: Locale,
    onDismiss: () -> Unit,
    onRetry: () -> Unit,
    onOpenArtifact: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val isKo = locale.language.equals("ko", ignoreCase = true)
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.screen,
        contentColor = colors.foreground,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = state.file.fileName,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (onOpenArtifact != null) {
                    TextButton(
                        onClick = onOpenArtifact,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            text = if (isKo) "아티팩트 열기" else "Open Artifact",
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                        )
                    }
                }
                TextButton(
                    onClick = onDismiss,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (isKo) "닫기" else "Close",
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                }
            }
            val meta = listOf(state.file.fileKind.label(locale), state.file.sizeLabel)
                .filter { it.isNotBlank() }
                .joinToString(" · ")
            if (meta.isNotBlank()) {
                Text(text = meta, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 460.dp)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when {
                    state.isLoading -> Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = colors.foregroundMuted)
                        Text(
                            text = if (isKo) "미리보기 불러오는 중…" else "Loading preview…",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                    state.errorMessage != null -> {
                        Text(text = state.errorMessage, style = MaterialTheme.typography.bodyMedium, color = colors.danger)
                        TextButton(onClick = onRetry, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                            Text(if (isKo) "다시 시도" else "Try again", style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                        }
                    }
                    state.preview is GoatBotFilePreview.Text -> {
                        Surface(
                            modifier = Modifier.fillMaxWidth(),
                            shape = RoundedCornerShape(12.dp),
                            color = colors.groupedCard,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            tonalElevation = 0.dp,
                            shadowElevation = 0.dp,
                        ) {
                            GoatSelectionContainer {
                                Text(
                                    text = state.preview.text,
                                    style = MaterialTheme.typography.bodySmall.copy(
                                        fontFamily = if (state.file.fileKind == GoatBotFileKind.CODE) FontFamily.Monospace else FontFamily.Default,
                                    ),
                                    color = colors.foreground,
                                    modifier = Modifier.padding(12.dp),
                                )
                            }
                        }
                        if (state.preview.truncated) {
                            Text(
                                text = if (isKo) "일부 내용만 미리보기로 표시됩니다." else "Preview truncated.",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    state.preview is GoatBotFilePreview.Image -> {
                        val decodeState by produceState<BotImageDecodeState>(
                            initialValue = BotImageDecodeState.Decoding,
                            key1 = state.preview.bytes,
                        ) {
                            value = withContext(Dispatchers.Default) {
                                val img = decodeBoundedMediaBitmap(state.preview.bytes, targetWidthPx = 1024)?.image
                                if (img != null) BotImageDecodeState.Ready(img) else BotImageDecodeState.Failed
                            }
                        }
                        when (val current = decodeState) {
                            BotImageDecodeState.Decoding -> Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = colors.foregroundMuted)
                                Text(
                                    text = if (isKo) "미리보기 불러오는 중…" else "Loading preview…",
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foregroundMuted,
                                )
                            }
                            is BotImageDecodeState.Ready -> {
                                val context = LocalContext.current
                                val image = state.preview
                                val shareFailed = if (isKo) "공유 시트를 열 수 없어요. 다시 시도해 주세요." else "Could not open the share sheet. Try again."
                                ZoomableImagePreview(
                                    bitmap = current.bitmap,
                                    contentDescription = state.file.fileName,
                                    title = state.file.fileName,
                                    mimeType = image.mimeType,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(12.dp)),
                                    onShare = {
                                        runCatching {
                                            shareBotLibraryFile(context, state.file.fileName, BotLibraryContent(image.mimeType, image.bytes))
                                        }.onFailure { Toast.makeText(context, shareFailed, Toast.LENGTH_SHORT).show() }
                                    },
                                )
                            }
                            BotImageDecodeState.Failed -> Text(
                                text = if (isKo) "이미지를 디코딩할 수 없습니다." else "Could not decode image preview.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    state.preview is GoatBotFilePreview.Unavailable -> {
                        Text(
                            text = state.preview.reason,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            Spacer(modifier = Modifier.size(4.dp))
        }
    }
}

private sealed interface BotImageDecodeState {
    data object Decoding : BotImageDecodeState
    data class Ready(val bitmap: ImageBitmap) : BotImageDecodeState
    data object Failed : BotImageDecodeState
}
