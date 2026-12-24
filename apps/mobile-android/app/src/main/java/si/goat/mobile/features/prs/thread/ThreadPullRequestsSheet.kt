package si.goat.mobile.features.prs.thread

import android.content.ClipData
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import si.goat.mobile.R
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.ThreadPullRequestLink
import si.goat.mobile.features.prs.data.capitalizeTerm
import si.goat.mobile.features.prs.ui.PullRequestCircleButton
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.features.prs.ui.PullRequestSheetHeader
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * `ThreadPullRequests` form sheet (0.55 detent).
 *
 * Ports Android branch of:
 * - apps/mobile/src/features/threads/ThreadPullRequestsSheet.tsx:22-133
 * - apps/mobile/src/features/threads/useLinkedPullRequestActions.ts:28-185
 */
@Composable
fun ThreadPullRequestsSheet(
    ref: GoatThreadRef,
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
) {
    val scope = rememberCoroutineScope()
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val holder = rememberRetained(retainedKey("ThreadPullRequestsStateHolder", coreClient, ref)) { retainedScope ->
        ThreadPullRequestsStateHolder(ref = ref, coreClient = coreClient, scope = retainedScope)
    }
    LaunchedEffect(holder) { holder.load() }
    val state by holder.uiState.collectAsStateWithLifecycle()

    ThreadPullRequestsSheetContent(
        state = state,
        menuActionsFor = holder::menuActionsFor,
        canOpenPullRequest = { link ->
            val projectId = link.projectId ?: return@ThreadPullRequestsSheetContent false
            navigator.canDraw(GoatRoute.PullRequest(ref.environmentId, projectId, link.repository, link.number))
        },
        onClose = { navigator.goBack() },
        onRetry = holder::load,
        onOpenPullRequest = { link ->
            val projectId = link.projectId
            if (projectId == null) {
                holder.showOpenError(link)
            } else {
                val route = GoatRoute.PullRequest(ref.environmentId, projectId, link.repository, link.number)
                if (navigator.canDraw(route)) {
                    navigator.replace(route)
                } else {
                    holder.showOpenError(link)
                }
            }
        },
        onLinkSubmit = holder::linkPullRequest,
        onMenuAction = { link, actionId ->
            when (actionId) {
                ThreadPullRequestsStateHolder.ACTION_COPY -> copyToClipboard(context, link.url)
                ThreadPullRequestsStateHolder.ACTION_BROWSER -> {
                    if (!openExternalUrl(context, link.url)) holder.showOpenError(link)
                }
                ThreadPullRequestsStateHolder.ACTION_WATCH -> holder.toggleWatch(link)
                ThreadPullRequestsStateHolder.ACTION_UNLINK -> holder.unlinkPullRequest(link)
            }
        },
        onDismissAlert = holder::dismissAlert,
        modifier = modifier,
    )
}

@Composable
internal fun ThreadPullRequestsSheetContent(
    state: ThreadPullRequestsUiState,
    menuActionsFor: (ThreadPullRequestLink) -> List<PullRequestMenuItem>,
    canOpenPullRequest: (ThreadPullRequestLink) -> Boolean,
    onClose: () -> Unit,
    onRetry: () -> Unit,
    onOpenPullRequest: (ThreadPullRequestLink) -> Unit,
    onLinkSubmit: (String) -> Unit,
    onMenuAction: (ThreadPullRequestLink, String) -> Unit,
    onDismissAlert: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var linkPromptOpen by remember { mutableStateOf(false) }

    Column(
        modifier
            .fillMaxSize()
            .background(colors.card)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        PullRequestSheetHeader(
            title = tr(state.title),
            onClose = onClose,
            closeIsBack = true,
            actions = {
                if (state.canLink) {
                    PullRequestCircleButton(
                        icon = Icons.Rounded.Add,
                        contentDescription = tr("Link ${state.terminology.singular}"),
                        onClick = { linkPromptOpen = true },
                    )
                }
            },
        )

        when {
            state.isLoading -> {
                Box(
                    Modifier.fillMaxWidth().padding(vertical = 48.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(24.dp),
                    )
                }
            }
            state.error != null -> {
                PullRequestEmptyState(
                    title = if (state.isUnavailable) "Environment offline" else tr("Couldn't load ${state.terminology.plural}"),
                    detail = state.error,
                    actionLabel = if (state.isUnavailable) null else stringResource(R.string.action_try_again),
                    onAction = if (state.isUnavailable) null else onRetry,
                )
            }
            state.lines.isEmpty() -> {
                Text(
                    text = tr.message(state.emptyMessage),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 24.dp, bottom = 32.dp, start = 24.dp, end = 24.dp),
                )
            }
            else -> {
                LazyColumn(
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(start = 8.dp, end = 8.dp, bottom = 24.dp),
                ) {
                    state.headerCountLabel?.let { countLabel ->
                        item(key = "header-count") {
                            Text(
                                text = countLabel,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 4.dp),
                            )
                        }
                    }
                    itemsIndexed(state.lines, key = { _, line -> line.key }) { index, line ->
                        LinkedPullRequestRow(
                            line = line,
                            separator = index < state.lines.lastIndex,
                            canOpen = canOpenPullRequest(line.link),
                            menuItems = menuActionsFor(line.link),
                            onOpen = { onOpenPullRequest(line.link) },
                            onSelectMenu = { item -> onMenuAction(line.link, item.id) },
                        )
                    }
                }
            }
        }
    }

    if (linkPromptOpen) {
        LinkPullRequestDialog(
            terminology = state.terminology,
            onDismiss = { linkPromptOpen = false },
            onConfirm = { input ->
                linkPromptOpen = false
                onLinkSubmit(input)
            },
        )
    }

    state.alert?.let { alert ->
        AlertDialog(
            onDismissRequest = onDismissAlert,
            containerColor = colors.card,
            title = {
                Text(tr(alert.title), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            },
            text = {
                Text(tr.message(alert.message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            },
            confirmButton = {
                TextButton(onClick = onDismissAlert, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                    Text("OK", style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                }
            },
        )
    }
}

@Composable
private fun LinkPullRequestDialog(
    terminology: ChangeRequestTerminology,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var value by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = {
            Text(
                text = tr("Link ${terminology.singular}"),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    text = tr("Paste a ${terminology.singular} URL, or enter 123 / #123 for this thread's repository."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                OutlinedTextField(
                    value = value,
                    onValueChange = { value = it },
                    singleLine = true,
                    placeholder = {
                        Text(
                            text = "${terminology.singular.capitalizeTerm()} URL or #42",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundTertiary,
                        )
                    },
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                Text(tr("Cancel"), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
            }
        },
        confirmButton = {
            TextButton(
                onClick = { onConfirm(value) },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(tr("Link"), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            }
        },
    )
}

private fun copyToClipboard(context: Context, text: String) {
    val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    manager.setPrimaryClip(ClipData.newPlainText("Pull request link", text))
}

private fun openExternalUrl(context: Context, url: String): Boolean = try {
    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    context.startActivity(intent)
    true
} catch (_: Throwable) {
    false
}
