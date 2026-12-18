package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * 120Hz-ready thread detail surface:
 * - `LazyColumn(reverseLayout = true)` with composite keys (`kind:id`) + `contentType`.
 * - `derivedStateOf { listState.canScrollBackward }` for jump-to-latest pill without per-pixel recomposition.
 * - Active streaming text batched via `withFrameNanos` and read strictly in a leaf composable
 *   without `animateItem()` on the streaming item.
 * - `imePadding()` + `navigationBarsPadding()` for smooth keyboard transitions.
 */
@Composable
fun ThreadDetailScreen(
    threadId: String,
    coreClient: GoatCoreClient,
    onNavigateBack: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val detail by remember(coreClient, threadId) {
        coreClient.observeThread(threadId)
    }.collectAsStateWithLifecycle()
    val streamingFlow = remember(coreClient, threadId) {
        coreClient.observeStreamingDelta(threadId)
    }
    val framePacedStreamState = rememberFramePacedStreamingText(streamingFlow)

    val listState = rememberLazyListState()
    val showJumpToLatest by remember(listState) {
        derivedStateOf { listState.canScrollBackward }
    }
    val scope = rememberCoroutineScope()
    var draftText by rememberSaveable(threadId) { mutableStateOf("") }
    var composerFeedback by remember(threadId) { mutableStateOf<String?>(null) }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (onNavigateBack != null) {
                IconButton(
                    onClick = onNavigateBack,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                        contentDescription = stringResource(R.string.action_back),
                        tint = colors.foreground,
                    )
                }
            }

            Column(modifier = Modifier.weight(1f).padding(horizontal = 8.dp)) {
                Text(
                    text = detail?.title ?: "Thread",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val subtitle = detail?.let { "${it.environmentName} · ${it.modelLabel}" }
                    ?: "Waiting for core runtime"
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            val items = detail?.items.orEmpty()
            if (items.isEmpty()) {
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(24.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Surface(
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        color = colors.card,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(20.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                text = "Ready for messages",
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = "This surface binds to Rust ThreadSessionHandle and GoatThreadFeedCore in M3-B.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            } else {
                // Reverse layout expects newest items first (index 0 at bottom).
                LazyColumn(
                    state = listState,
                    reverseLayout = true,
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    items(
                        items = items,
                        key = { item -> item.compositeKey },
                        contentType = { item -> item.kind },
                    ) { item ->
                        // Streaming items intentionally omit animateItem() to avoid 120Hz layout thrash.
                        ThreadFeedRow(
                            item = item,
                            streamingState = if (item.isStreaming) framePacedStreamState else null,
                        )
                    }
                }
            }

            if (showJumpToLatest) {
                SmallFloatingActionButton(
                    onClick = {
                        scope.launch { listState.animateScrollToItem(0) }
                    },
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(16.dp)
                        .size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.KeyboardArrowDown,
                        contentDescription = "Jump to latest message",
                    )
                }
            }
        }

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.screen)
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (composerFeedback != null) {
                Text(
                    text = composerFeedback.orEmpty(),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = draftText,
                    onValueChange = {
                        draftText = it
                        composerFeedback = null
                    },
                    placeholder = { Text("Message GOAT 2") },
                    maxLines = 4,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.weight(1f),
                )

                Surface(
                    onClick = {
                        val outgoing = draftText
                        scope.launch {
                            when (val result = coreClient.sendMessage(threadId, outgoing)) {
                                CoreActionResult.Accepted -> {
                                    draftText = ""
                                    composerFeedback = null
                                }

                                is CoreActionResult.Unavailable -> composerFeedback = result.reason
                                is CoreActionResult.Rejected -> composerFeedback = result.message
                            }
                        }
                    },
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    color = colors.primary,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.Send,
                            contentDescription = "Send message",
                            tint = colors.onPrimary,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ThreadFeedRow(
    item: ThreadFeedItem,
    streamingState: State<String>?,
) {
    val colors = GoatTheme.colors
    val surfaceColor = when (item.kind) {
        ThreadMessageKind.USER -> colors.groupedCard
        ThreadMessageKind.ASSISTANT -> colors.card
        ThreadMessageKind.TOOL -> colors.groupedCard
        ThreadMessageKind.SYSTEM -> colors.screen
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = surfaceColor,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = item.authorLabel,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
                Text(
                    text = item.timestampLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }

            if (streamingState != null) {
                StreamingBodyLeaf(
                    baseBody = item.body,
                    streamingState = streamingState,
                )
            } else {
                Text(
                    text = item.body,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                )
            }
        }
    }
}

/**
 * Leaf composable isolating high-frequency streaming token reads so parent feed rows do not
 * recompose on every incoming delta.
 */
@Composable
private fun StreamingBodyLeaf(
    baseBody: String,
    streamingState: State<String>,
) {
    val delta = streamingState.value
    Text(
        text = if (delta.isEmpty()) baseBody else baseBody + delta,
        style = MaterialTheme.typography.bodyLarge,
        color = GoatTheme.colors.foreground,
    )
}

/**
 * Batches rapid streaming token updates to Choreographer frame boundaries (`withFrameNanos`) so
 * multi-token bursts commit at most once per display refresh.
 */
@Composable
fun rememberFramePacedStreamingText(source: StateFlow<String>): State<String> {
    val rendered = remember(source) { mutableStateOf(source.value) }
    LaunchedEffect(source) {
        source.collect { latest ->
            if (rendered.value != latest) {
                withFrameNanos {
                    rendered.value = source.value
                }
            }
        }
    }
    return rendered
}
