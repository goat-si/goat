package si.goat.mobile.features.threads.find

import androidx.activity.compose.BackHandler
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.designsystem.components.requestFocusWhenShown
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val FindHairlineHeight = 0.5.dp

private val FindQueryStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 15.sp,
    lineHeight = 20.sp,
)

private val FindCaptionStyle = TextStyle(
    fontFamily = FontFamily.SansSerif,
    fontWeight = FontWeight.Normal,
    fontSize = 13.sp,
    lineHeight = 18.sp,
)

/**
 * Recessed Precision in-thread Conversation Find bar aligned with iOS `ConversationFindBarView.swift`
 * and RN `ConversationFindBar.tsx`.
 *
 * Uses one flat opaque `16.dp` raised card (`colors.card`, `1.dp` `colors.border`), a plain
 * borderless query field (zero nested bordered boxes), tabular match counter, previous/next/
 * close controls meeting the `48.dp` Android touch floor, and a `0.5.dp` hairline divider above
 * the contextual excerpt or status row.
 */
@Composable
fun ConversationFindBar(
    entries: List<ConversationFindEntry>,
    hasOlderHistory: Boolean,
    onRevealMatch: (ConversationFindMatch) -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
    placeholder: String = FIND_THREAD_PLACEHOLDER.resolve(),
    startEntryId: String? = null,
    initialQuery: String = "",
    openId: Int = 0,
    onQueryChange: (String) -> Unit = {},
    isLoadingOlder: Boolean = false,
    onLoadOlder: (() -> Unit)? = null,
    onSearchHistory: ((String) -> Unit)? = null,
    surface: ConversationFindSurface = ConversationFindSurface.THREAD,
    threadId: String? = null,
    historySearchClient: HistorySearchClient? = null,
    onOpenHistoryHit: ((HistorySearchHit, String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val clampedInitialQuery = initialQuery.take(FIND_QUERY_MAX_LENGTH)
    // RN keeps the query per conversation (conversationFindStore.ts:40-57): the host passes the
    // stored query back in when find reopens on the same conversation.
    var state by remember(startEntryId) {
        mutableStateOf(
            ConversationFindState(
                query = clampedInitialQuery,
                settledQuery = clampedInitialQuery,
                startEntryId = startEntryId,
            ),
        )
    }
    // RN ConversationFind.tsx:64,85,169: hide Search history on remote-machine threads and when no host screen
    // can open a hit.
    val effectiveHistoryClient = historySearchClientFor(threadId, historySearchClient, canOpenHit = onOpenHistoryHit != null)
    var historySheetQuery by remember(threadId) { mutableStateOf<String?>(null) }
    val focusRequester = remember { FocusRequester() }
    val entriesNow = rememberUpdatedState(entries)
    val revealNow = rememberUpdatedState(onRevealMatch)

    // RN ConversationFindBar.tsx:121-123,161: focus the query field when opened or re-opened.
    LaunchedEffect(openId) {
        focusRequester.requestFocusWhenShown()
    }

    LaunchedEffect(state.query) {
        if (state.query == state.settledQuery) return@LaunchedEffect
        delay(FIND_SETTLE_MS)
        val found = findConversationMatches(entriesNow.value, state.query)
        state = state.settle(found)
    }

    val matches = remember(entries, state.settledQuery) {
        findConversationMatches(entries, state.settledQuery)
    }
    val matchesNow = rememberUpdatedState(matches)
    val hasMatches = matches.isNotEmpty()
    // RN ConversationFindBar.tsx:107-119: auto-reveal once per settled query when matches exist
    // (including when Load older brings the first matches in), skipping history-hit jumps.
    LaunchedEffect(state.isSettled, state.settledQuery, hasMatches) {
        val autoReveal = state.resolveAutoReveal(matchesNow.value)
        if (autoReveal.state != state) {
            state = autoReveal.state
        }
        autoReveal.match?.let { revealNow.value(it) }
    }

    val displayIndex = resolveFindDisplayIndex(state, matches)
    val counter = findCounterText(state.settledQuery, displayIndex, matches.size)
    val counterLabel = findAccessibilityLabel(state.settledQuery, displayIndex, matches.size)?.resolve()
    val active = matches.getOrNull(displayIndex)
    val excerpt = if (state.isSettled && active != null && state.query.trim().isNotEmpty()) {
        findExcerpt(active)
    } else {
        null
    }
    val showNoResults = state.isSettled && state.query.trim().isNotEmpty() && matches.isEmpty()
    val showSearching = !state.isSettled && state.query.trim().isNotEmpty() && hasOlderHistory
    val canStep = state.isSettled && matches.isNotEmpty()
    val showSearchHistory = onSearchHistory != null || effectiveHistoryClient != null
    val hasSecondaryActions = (hasOlderHistory && onLoadOlder != null) || showSearchHistory
    val showsSecondaryRow = excerpt != null || showNoResults || showSearching || hasSecondaryActions

    fun updateQuery(nextQuery: String) {
        val updated = state.withQuery(nextQuery)
        state = updated
        onQueryChange(updated.query)
    }

    fun step(delta: Int) {
        if (!state.isSettled || matches.isEmpty()) return
        val next = state.step(delta, matches)
        state = next
        val nextIndex = resolveFindDisplayIndex(next, matches)
        matches.getOrNull(nextIndex)?.let(onRevealMatch)
    }

    BackHandler(onBack = onClose)

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Rounded.Search,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier
                        .padding(start = 12.dp, end = 6.dp)
                        .size(16.dp),
                )
                BasicTextField(
                    value = state.query,
                    onValueChange = ::updateQuery,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .focusRequester(focusRequester)
                        .semantics { contentDescription = placeholder },
                    singleLine = true,
                    textStyle = FindQueryStyle.copy(color = colors.foreground),
                    cursorBrush = SolidColor(colors.foreground),
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.None,
                        autoCorrectEnabled = false,
                        imeAction = ImeAction.Search,
                    ),
                    keyboardActions = KeyboardActions(onSearch = { step(-1) }),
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
                                    style = FindQueryStyle,
                                    color = colors.foregroundTertiary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            innerTextField()
                        }
                    },
                )
                if (counter.isNotEmpty()) {
                    Text(
                        text = counter,
                        style = FindCaptionStyle.copy(
                            fontFeatureSettings = GoatTokens.TabularFontFeature,
                        ),
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        softWrap = false,
                        modifier = Modifier
                            .padding(horizontal = 4.dp)
                            .semantics {
                                liveRegion = LiveRegionMode.Polite
                                if (counterLabel != null) contentDescription = counterLabel
                            },
                    )
                }
                FindIconButton(
                    icon = Icons.Rounded.KeyboardArrowUp,
                    iconSize = 18.dp,
                    tint = colors.foreground,
                    label = stringResource(R.string.w11f_find_previous_match),
                    enabled = canStep,
                    onClick = { step(-1) },
                )
                FindIconButton(
                    icon = Icons.Rounded.KeyboardArrowDown,
                    iconSize = 18.dp,
                    tint = colors.foreground,
                    label = stringResource(R.string.w11f_find_next_match),
                    enabled = canStep,
                    onClick = { step(1) },
                )
                FindIconButton(
                    icon = Icons.Rounded.Close,
                    iconSize = 18.dp,
                    tint = colors.foreground,
                    label = stringResource(R.string.w11f_find_close),
                    enabled = true,
                    onClick = onClose,
                )
            }
            if (showsSecondaryRow) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 10.dp)
                        .height(FindHairlineHeight)
                        .background(colors.divider),
                )
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(
                            horizontal = 12.dp,
                            vertical = if (hasSecondaryActions) 0.dp else 9.dp,
                        ),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(modifier = Modifier.weight(1f)) {
                        if (excerpt != null) {
                            Text(
                                text = buildAnnotatedString {
                                    withStyle(SpanStyle(color = colors.foregroundMuted)) {
                                        append(excerpt.before)
                                    }
                                    withStyle(
                                        SpanStyle(
                                            color = colors.foreground,
                                            fontWeight = FontWeight.SemiBold,
                                        ),
                                    ) {
                                        append(excerpt.match)
                                    }
                                    withStyle(SpanStyle(color = colors.foregroundMuted)) {
                                        append(excerpt.after)
                                    }
                                },
                                style = FindCaptionStyle,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        } else if (showNoResults || showSearching) {
                            Text(
                                text = if (showNoResults) {
                                    findNoResultsText(hasOlderHistory).resolve()
                                } else {
                                    stringResource(R.string.w11f_find_searching_loaded)
                                },
                                style = FindCaptionStyle,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    if (hasOlderHistory && onLoadOlder != null) {
                        Box(
                            modifier = Modifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .clickable(
                                    enabled = !isLoadingOlder,
                                    role = Role.Button,
                                    onClick = onLoadOlder,
                                )
                                .padding(horizontal = 4.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = stringResource(
                                    if (isLoadingOlder) R.string.w11f_find_loading else R.string.w11f_find_load_older,
                                ),
                                style = FindCaptionStyle.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground.copy(alpha = if (isLoadingOlder) 0.45f else 1f),
                                maxLines = 1,
                                softWrap = false,
                            )
                        }
                    }
                    if (showSearchHistory) {
                        val historyLabel = findSearchHistoryLabel().resolve()
                        Row(
                            modifier = Modifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .semantics { contentDescription = historyLabel }
                                .clickable(role = Role.Button) {
                                    val trimmed = state.query.trim()
                                    if (effectiveHistoryClient != null) {
                                        historySheetQuery = trimmed
                                    }
                                    onSearchHistory?.invoke(trimmed)
                                }
                                .padding(horizontal = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.History,
                                contentDescription = null,
                                tint = colors.foreground,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = historyLabel,
                                style = FindCaptionStyle.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                                maxLines = 1,
                                softWrap = false,
                            )
                        }
                    }
                }
            }
        }
    }

    val openSheetQuery = historySheetQuery
    if (effectiveHistoryClient != null && threadId != null && openSheetQuery != null) {
        HistorySearchSheet(
            client = effectiveHistoryClient,
            threadId = threadId,
            thisLabel = findHistoryThisLabel(surface).resolve(),
            initialQuery = openSheetQuery,
            onClose = { historySheetQuery = null },
            onOpenHit = { hit, query ->
                historySheetQuery = null
                val parsedCurrent = HostScopedThreadId.parse(threadId)
                val parsedHit = HostScopedThreadId.parse(hit.threadId, hit.environmentId.orEmpty())
                val sameThread = parsedHit.threadId == parsedCurrent.threadId &&
                    (parsedCurrent.environmentId.isBlank() || parsedHit.environmentId.isBlank() || parsedHit.environmentId == parsedCurrent.environmentId)
                if (sameThread) {
                    val rowId = hit.messageId?.let { ThreadItemIds.rowOf(parsedCurrent.threadId, it) }
                    val updated = state.openFromHistoryHit(query = query, startEntryId = rowId)
                    state = updated
                    onQueryChange(updated.query)
                    if (onOpenHistoryHit != null) {
                        onOpenHistoryHit(hit, query)
                    } else if (rowId != null) {
                        val hitMatches = findConversationMatches(entriesNow.value, updated.settledQuery)
                        val hitIndex = resolveFindDisplayIndex(updated, hitMatches)
                        hitMatches.getOrNull(hitIndex)
                            ?.takeIf { it.entryId == rowId }
                            ?.let(revealNow.value)
                    }
                } else {
                    onOpenHistoryHit?.invoke(hit, query)
                }
            },
        )
    }
}

@Composable
private fun FindIconButton(
    icon: ImageVector,
    iconSize: Dp,
    tint: Color,
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.size(GoatTokens.MinTouchTarget),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = label,
            tint = if (enabled) tint else tint.copy(alpha = 0.38f),
            modifier = Modifier.size(iconSize),
        )
    }
}
