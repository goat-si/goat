package si.goat.mobile.features.agentawareness

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChevronRight
import androidx.compose.material.icons.outlined.Group
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * RN `backgroundKindLabel` (apps/mobile/src/features/threads/ThreadBackgroundWorkSheet.tsx:32-43).
 */
internal fun backgroundKindLabel(kind: String): String = when (kind) {
    "subagent" -> "Subagent"
    "command" -> "Command"
    "monitor" -> "Monitor"
    "background_task" -> "Background task"
    else -> kind.replaceFirstChar { it.uppercaseChar() }
}

/**
 * Native sheet for `GoatRouteName.ThreadBackgroundWork`.
 * RN truth: apps/mobile/src/features/threads/ThreadBackgroundWorkSheet.tsx:32-183.
 */
@Composable
fun ThreadBackgroundWorkSheet(
    threadId: String,
    repository: AgentAwarenessRepository,
    onBack: () -> Unit,
    canOpenChildThread: (String) -> Boolean,
    onOpenChildThread: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var snapshot by remember(threadId) { mutableStateOf<ThreadAgentAwarenessSnapshot?>(null) }
    var loading by remember(threadId) { mutableStateOf(true) }
    var loadError by remember(threadId) { mutableStateOf<String?>(null) }
    var reloadNonce by remember(threadId) { mutableIntStateOf(0) }

    LaunchedEffect(repository, threadId, reloadNonce) {
        loading = true
        loadError = null
        repository.loadThreadAwareness(threadId).fold(
            onSuccess = { loaded ->
                snapshot = loaded
                loading = false
            },
            onFailure = { error ->
                loadError = error.message?.takeIf { it.isNotBlank() } ?: "Could not load background work."
                loading = false
            },
        )
    }

    val tasks = remember(snapshot) {
        val raw = snapshot?.backgroundTasks.orEmpty()
        if (raw.isEmpty()) {
            emptyList()
        } else {
            val waiting = raw.any { it.waiting || it.kind == "subagent" || it.kind == "background_task" }
            CapsuleStopPolicy.presentBackground(raw, waiting).items
        }
    }

    ThreadBackgroundWorkSheetContent(
        tasks = tasks,
        loading = loading,
        loadError = loadError,
        onBack = onBack,
        onRetry = { reloadNonce += 1 },
        canOpenChildThread = canOpenChildThread,
        onOpenChildThread = onOpenChildThread,
        modifier = modifier,
    )
}

@Composable
internal fun ThreadBackgroundWorkSheetContent(
    tasks: List<BackgroundTask>,
    loading: Boolean,
    loadError: String?,
    onBack: () -> Unit,
    onRetry: () -> Unit,
    canOpenChildThread: (String) -> Boolean,
    onOpenChildThread: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.card),
    ) {
        SheetHeaderBar(title = "Background work", onBack = onBack)
        when {
            loading -> Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 32.dp),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(24.dp),
                    strokeWidth = 2.dp,
                    color = colors.foregroundMuted,
                )
            }
            loadError != null -> Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 24.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    text = loadError,
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                    textAlign = TextAlign.Center,
                )
                TextButton(
                    onClick = onRetry,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(text = "Retry", color = colors.foreground, fontSize = 14.sp)
                }
            }
            tasks.isEmpty() -> Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 24.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "Nothing running in the background.",
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                    textAlign = TextAlign.Center,
                )
            }
            else -> LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
            ) {
                items(tasks, key = { it.id }) { task ->
                    BackgroundWorkRow(
                        item = task,
                        openableChildId = task.childThreadId?.takeIf(canOpenChildThread),
                        onOpen = onOpenChildThread,
                    )
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 20.dp)
                            .height(GoatTokens.BorderWidth)
                            .background(colors.border),
                    )
                }
            }
        }
    }
}

@Composable
private fun BackgroundWorkRow(
    item: BackgroundTask,
    openableChildId: String?,
    onOpen: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val icon = when {
        item.kind == "subagent" -> Icons.Outlined.Group
        CapsuleStopPolicy.isPullRequestWatchTaskId(item.id) -> Icons.Outlined.Visibility
        item.kind == "monitor" -> Icons.Outlined.Schedule
        else -> Icons.Outlined.Terminal
    }
    val kindLabel = backgroundKindLabel(item.kind)

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .then(
                if (openableChildId != null) {
                    Modifier.clickable(
                        interactionSource = remember(item.id) { MutableInteractionSource() },
                        indication = ripple(),
                        role = Role.Button,
                        onClick = { onOpen(openableChildId) },
                    )
                } else {
                    Modifier
                },
            )
            .semantics(mergeDescendants = true) {
                if (openableChildId != null) {
                    contentDescription = "Open subagent ${item.label}"
                }
            }
            .padding(horizontal = 20.dp, vertical = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            modifier = Modifier.size(16.dp),
            tint = colors.foregroundMuted,
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = item.label,
                color = colors.foreground,
                fontSize = 14.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = kindLabel,
                color = colors.foregroundMuted,
                fontSize = 12.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (openableChildId != null) {
            Icon(
                imageVector = Icons.Outlined.ChevronRight,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = colors.foregroundTertiary,
            )
        }
    }
}
