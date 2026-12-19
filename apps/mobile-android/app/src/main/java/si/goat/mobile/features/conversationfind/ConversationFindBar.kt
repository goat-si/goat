package si.goat.mobile.features.conversationfind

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
import androidx.compose.material.icons.rounded.Cancel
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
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
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
 * borderless query field (zero nested bordered boxes), tabular match counter, clear/previous/next/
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
    startEntryId: String? = null,
    initialQuery: String = "",
    onQueryChange: (String) -> Unit = {},
    isLoadingOlder: Boolean = false,
    onLoadOlder: (() -> Unit)? = null,
    onSearchHistory: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    // RN keeps the query per conversation (conversationFindStore.ts:40-57): the host passes the
    // stored query back in when find reopens on the same conversation.
    var state by remember(startEntryId) {
        mutableStateOf(
            ConversationFindState(
                query = initialQuery.take(FIND_QUERY_MAX_LENGTH),
                startEntryId = startEntryId,
            ),
        )
    }
    val entriesNow = rememberUpdatedState(entries)
    val revealNow = rememberUpdatedState(onRevealMatch)

    LaunchedEffect(state.query) {
        delay(FIND_SETTLE_MS)
        val query = state.query
        val found = findConversationMatches(entriesNow.value, query)
        val settled = state.settle(found)
        state = settled
        if (query.trim().isNotEmpty()) {
            found.getOrNull(settled.index)?.let { revealNow.value(it) }
        }
    }

    val matches = remember(entries, state.settledQuery) {
        findConversationMatches(entries, state.settledQuery)
    }
    val displayIndex = if (matches.isEmpty()) 0 else state.index.coerceIn(0, matches.lastIndex)
    val counter = findCounterText(state.settledQuery, displayIndex, matches.size)
    val counterLabel = findAccessibilityLabel(state.settledQuery, displayIndex, matches.size)
    val active = matches.getOrNull(displayIndex)
    val excerpt = if (state.isSettled && active != null && state.query.trim().isNotEmpty()) {
        findExcerpt(active)
    } else {
        null
    }
    val showNoResults = state.isSettled && state.query.trim().isNotEmpty() && matches.isEmpty()
    val showSearching = !state.isSettled && state.query.trim().isNotEmpty() && hasOlderHistory
    val canStep = state.isSettled && matches.isNotEmpty()
    val hasSecondaryActions = (hasOlderHistory && onLoadOlder != null) || onSearchHistory != null
    val showsSecondaryRow = excerpt != null || showNoResults || showSearching || hasSecondaryActions

    fun updateQuery(nextQuery: String) {
        val updated = state.withQuery(nextQuery)
        state = updated
        onQueryChange(updated.query)
    }

    fun step(delta: Int) {
        val next = state.step(delta, matches.size)
        if (next == state) return
        state = next
        matches.getOrNull(next.index)?.let(onRevealMatch)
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
                        .semantics { contentDescription = "Find in thread" },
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
                                    text = "Find in thread",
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
                if (state.query.isNotEmpty()) {
                    FindIconButton(
                        icon = Icons.Rounded.Cancel,
                        iconSize = 16.dp,
                        tint = colors.foregroundMuted,
                        label = "Clear search query",
                        enabled = true,
                        onClick = { updateQuery("") },
                    )
                }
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
                    label = "Previous match",
                    enabled = canStep,
                    onClick = { step(-1) },
                )
                FindIconButton(
                    icon = Icons.Rounded.KeyboardArrowDown,
                    iconSize = 18.dp,
                    tint = colors.foreground,
                    label = "Next match",
                    enabled = canStep,
                    onClick = { step(1) },
                )
                FindIconButton(
                    icon = Icons.Rounded.Close,
                    iconSize = 18.dp,
                    tint = colors.foreground,
                    label = "Close find",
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
                                    findNoResultsText(hasOlderHistory)
                                } else {
                                    "Searching loaded messages"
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
                                text = if (isLoadingOlder) "Loading…" else "Load older",
                                style = FindCaptionStyle.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground.copy(alpha = if (isLoadingOlder) 0.45f else 1f),
                                maxLines = 1,
                                softWrap = false,
                            )
                        }
                    }
                    if (onSearchHistory != null) {
                        Row(
                            modifier = Modifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .semantics { contentDescription = "Search history" }
                                .clickable(role = Role.Button) {
                                    onSearchHistory(state.query.trim())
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
                                text = "History",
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
