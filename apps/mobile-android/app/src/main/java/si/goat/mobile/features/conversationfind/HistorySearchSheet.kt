package si.goat.mobile.features.conversationfind

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.R
import si.goat.mobile.features.wave11f.Wave11FText
import si.goat.mobile.features.wave11f.resolve
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private val HistoryHairlineHeight = 0.5.dp

private val HistoryHeaderTitleStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.SemiBold,
    fontSize = 18.sp,
    lineHeight = 24.sp,
)

private val HistoryInputStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 15.sp,
    lineHeight = 20.sp,
)

private val HistoryChipStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Medium,
    fontSize = 13.sp,
    lineHeight = 18.sp,
)

private val HistoryStatusStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 13.sp,
    lineHeight = 18.sp,
)

private val HistoryHitTitleStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.SemiBold,
    fontSize = 14.sp,
    lineHeight = 20.sp,
)

private val HistoryHitMetaStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 12.sp,
    lineHeight = 16.sp,
)

private val HistoryHitSnippetStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 14.sp,
    lineHeight = 20.sp,
)

/**
 * Native W4-1 history search sheet (RN HistorySearchSheet.tsx:71-204), opened from the find bar's
 * Search history action with its current words. Searches past messages in This thread / This chat,
 * Subtree, or All chats via [HistorySearchClient].
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HistorySearchSheet(
    client: HistorySearchClient,
    threadId: String,
    initialQuery: String,
    onClose: () -> Unit,
    onOpenHit: (HistorySearchHit, String) -> Unit,
    modifier: Modifier = Modifier,
    thisLabel: String = findHistoryThisLabel(ConversationFindSurface.THREAD).resolve(),
    debounceMs: Long = HISTORY_SEARCH_DEBOUNCE_MS,
) {
    val colors = GoatTheme.colors
    val coroutineScope = rememberCoroutineScope { Dispatchers.Main.immediate }
    val controller = remember(client, threadId, debounceMs) {
        HistorySearchController(
            client = client,
            threadId = threadId,
            initialQuery = initialQuery,
            scope = coroutineScope,
            debounceMs = debounceMs,
        )
    }
    LaunchedEffect(controller) {
        controller.start()
    }
    DisposableEffect(controller) {
        onDispose { controller.dispose() }
    }
    val state by controller.state.collectAsStateWithLifecycle()

    ModalBottomSheet(
        onDismissRequest = onClose,
        modifier = modifier,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = colors.screen,
        sheetMaxWidth = 880.dp,
    ) {
        HistorySearchSheetContent(
            state = state,
            thisLabel = thisLabel,
            autoFocusQuery = initialQuery.isEmpty(),
            onQueryChange = controller::onQueryChange,
            onSelectScope = controller::onScopeSelect,
            onRetry = controller::retry,
            onClose = onClose,
            onOpenHit = { hit -> onOpenHit(hit, controller.state.value.trimmedQuery) },
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 360.dp)
                .imePadding(),
        )
    }
}

@Composable
internal fun HistorySearchSheetContent(
    state: HistorySearchUiState,
    thisLabel: String,
    autoFocusQuery: Boolean,
    onQueryChange: (String) -> Unit,
    onSelectScope: (HistorySearchScope) -> Unit,
    onRetry: () -> Unit,
    onClose: () -> Unit,
    onOpenHit: (HistorySearchHit) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val focusRequester = remember { FocusRequester() }
    val placeholder = stringResource(R.string.w11f_find_history_placeholder)

    // RN HistorySearchSheet.tsx:153: focus only when opened without an initial query.
    LaunchedEffect(autoFocusQuery) {
        if (autoFocusQuery) {
            focusRequester.requestFocus()
        }
    }

    Column(
        modifier = modifier
            .background(colors.screen)
            .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(R.string.w11f_find_search_history),
                style = HistoryHeaderTitleStyle,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
            )
            IconButton(
                onClick = onClose,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = stringResource(R.string.w11f_find_history_close),
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
            }
        }

        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(12.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Search,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
                BasicTextField(
                    value = state.query,
                    onValueChange = onQueryChange,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .focusRequester(focusRequester)
                        .semantics { contentDescription = placeholder },
                    singleLine = true,
                    textStyle = HistoryInputStyle.copy(color = colors.foreground),
                    cursorBrush = SolidColor(colors.foreground),
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.None,
                        autoCorrectEnabled = false,
                        imeAction = ImeAction.Search,
                    ),
                    keyboardActions = KeyboardActions(onSearch = { onRetry() }),
                    decorationBox = { innerTextField ->
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            if (state.query.isEmpty()) {
                                Text(
                                    text = placeholder,
                                    style = HistoryInputStyle,
                                    color = colors.foregroundTertiary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            innerTextField()
                        }
                    },
                )
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .selectableGroup(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val thisLabelText = Wave11FText.Raw(thisLabel)
            for (scopeValue in HISTORY_SEARCH_SCOPES) {
                val selected = state.scope == scopeValue
                val chipLabel = historyScopeLabel(scopeValue, thisLabelText).resolve()
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = if (selected) colors.primary else colors.card,
                    border = if (selected) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .selectable(
                            selected = selected,
                            role = Role.Tab,
                            onClick = { onSelectScope(scopeValue) },
                        ),
                ) {
                    Box(
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .padding(horizontal = 14.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = chipLabel,
                            style = HistoryChipStyle,
                            color = if (selected) colors.onPrimary else colors.foreground,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                }
            }
        }

        if (state.showLocalOnlyBanner) {
            Text(
                text = stringResource(R.string.w11f_find_history_local_only),
                style = HistoryStatusStyle,
                color = colors.foregroundMuted,
            )
        }

        when {
            state.status == HistorySearchStatus.SEARCHING -> {
                Text(
                    text = stringResource(R.string.w11f_find_history_searching),
                    style = HistoryStatusStyle,
                    color = colors.foregroundMuted,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }

            state.status == HistorySearchStatus.FAILED -> {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button, onClick = onRetry),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    Text(
                        text = stringResource(R.string.w11f_find_history_failed),
                        style = HistoryStatusStyle,
                        color = colors.foregroundMuted,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
            }

            state.showEmptyState -> {
                Text(
                    text = stringResource(R.string.w11f_find_no_results),
                    style = HistoryStatusStyle,
                    color = colors.foregroundMuted,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }

        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f, fill = false),
        ) {
            itemsIndexed(
                items = state.hits,
                key = { index, hit -> "${hit.threadId}:${hit.messageId ?: "title"}:$index" },
            ) { _, hit ->
                HistoryHitRow(
                    hit = hit,
                    showTitle = state.showTitle,
                    onClick = { onOpenHit(hit) },
                )
            }
        }
    }
}

@Composable
private fun HistoryHitRow(
    hit: HistorySearchHit,
    showTitle: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val sourceLabel = historyHitSourceLabel(hit.source).resolve()
    val timestamp = remember(hit.messageCreatedAt) {
        formatHistoryHitTimestamp(hit.messageCreatedAt)
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .padding(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            if (showTitle) {
                Text(
                    text = historyHitDisplayTitle(hit),
                    style = HistoryHitTitleStyle,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = historyHitMetaLine(sourceLabel, timestamp),
                style = HistoryHitMetaStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = hit.snippet,
                style = HistoryHitSnippetStyle,
                color = colors.foreground,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(HistoryHairlineHeight)
                .background(colors.divider),
        )
    }
}
