package si.goat.mobile.features.notes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.DomainButton
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.designsystem.components.DomainEmptyState
import si.goat.mobile.designsystem.components.DomainHeader
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Conflict resolution screen — RN `apps/mobile/src/features/notes/NoteConflictRouteScreen.tsx`
 * (pushed card titled "Compare versions").
 */
@Composable
fun NoteConflictDestination(
    route: GoatRoute.NoteConflict,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val environmentId = route.params[NoteRouteParamKeys.ENVIRONMENT_ID].orEmpty()
    val path = route.params[NoteRouteParamKeys.PATH].orEmpty()
    val outboxController = remember(coreClient) { NotesOutboxRegistry.controllerFor(coreClient) }
    val outboxRows by outboxController.rows.collectAsStateWithLifecycle()
    val row = outboxRows.find { it.environmentId == environmentId && it.path == path }
    val hostOnline = workspace.hosts.find { it.id == environmentId }?.isOnline != false && !workspace.isOffline

    var access by remember(environmentId) {
        mutableStateOf(NotesEnvironmentAccess(canWrite = true, connected = hostOnline, knownEnvironment = true))
    }
    var pending by remember { mutableStateOf(false) }
    var error by rememberSaveable(environmentId, path) { mutableStateOf<String?>(null) }

    LaunchedEffect(coreClient, environmentId) {
        runCatching { outboxController.restore() }
            .onFailure { err -> error = notesErrorMessage(err).resolve(context.resources) }
        if (environmentId.isNotEmpty()) {
            when (val res = coreClient.loadNotesEnvironmentAccess(environmentId)) {
                is CoreValueResult.Success -> access = res.value
                is CoreValueResult.Failure -> access = NotesEnvironmentAccess(
                    canWrite = false,
                    connected = false,
                    knownEnvironment = true,
                )
            }
        }
    }

    val current = row?.current
    val diff = remember(row?.body, current?.body) {
        diffNoteLines(row?.body.orEmpty(), current?.body.orEmpty())
    }
    val allowed = canEditNoteDraft(access.canWrite, access.connected && hostOnline, access.knownEnvironment)

    fun resolve(choice: NoteConflictChoice) {
        if (pending) return
        pending = true
        scope.launch {
            try {
                resolveNoteConflictAndPop(
                    resolve = { outboxController.resolve(environmentId, path, choice) },
                    flush = {
                        flushNotesOutbox(coreClient, environmentId) {
                            access.canWrite && access.connected && hostOnline
                        }
                    },
                    onPop = { navigator.goBack() },
                )
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (err: Throwable) {
                error = notesErrorMessage(err).resolve(context.resources)
            } finally {
                pending = false
            }
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding(),
    ) {
        DomainHeader(
            title = stringResource(R.string.a8_notes_compare_versions),
            onBack = { navigator.goBack() },
            showBottomBorder = true,
        )
        if (row != null && current != null) {
            val emptyNoteLabel = stringResource(R.string.a8_notes_empty_note)
            Column(
                modifier = Modifier
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = stringResource(R.string.a8_notes_conflict_legend),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    val keepMineWarning = stringResource(R.string.a8_notes_conflict_keep_mine_warning)
                    val largeNoteNotice = stringResource(R.string.a8_notes_conflict_large_note)
                    val noteLine = if (diff.wholeBlock) "$keepMineWarning $largeNoteNotice" else keepMineWarning
                    Text(
                        text = noteLine,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                NoteVersionCard(
                    title = stringResource(R.string.a8_notes_conflict_on_phone),
                    status = stringResource(localizeNoteStatus(row.status ?: current.status)),
                    lines = diff.phone,
                    emptyLabel = emptyNoteLabel,
                )
                NoteVersionCard(
                    title = stringResource(R.string.a8_notes_conflict_on_hub),
                    status = stringResource(localizeNoteStatus(current.status)),
                    lines = diff.hub,
                    emptyLabel = emptyNoteLabel,
                )
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.screen)
                    .padding(horizontal = 16.dp, vertical = 12.dp)
                    .navigationBarsPadding(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                error?.let { GoatFeedbackBanner(message = it, isDanger = true) }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    DomainButton(
                        label = stringResource(R.string.a8_notes_conflict_use_theirs),
                        tone = DomainButtonTone.Secondary,
                        enabled = !pending,
                        onClick = { resolve(NoteConflictChoice.THEIRS) },
                        modifier = Modifier.weight(1f),
                    )
                    DomainButton(
                        label = stringResource(R.string.a8_notes_conflict_keep_mine),
                        tone = DomainButtonTone.Primary,
                        enabled = !pending && allowed,
                        onClick = { resolve(NoteConflictChoice.MINE) },
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        } else {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp)
                    .navigationBarsPadding(),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                DomainEmptyState(
                    title = stringResource(R.string.a8_notes_conflict_none_title),
                    message = stringResource(R.string.a8_notes_conflict_none_message),
                )
                DomainButton(
                    label = stringResource(R.string.a8_notes_back),
                    tone = DomainButtonTone.Secondary,
                    onClick = { navigator.goBack() },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

/**
 * Awaits conflict resolution and best-effort outbox flush before popping the destination so
 * disposing the composable scope cannot cancel the flush RPC mid-flight.
 */
internal suspend fun resolveNoteConflictAndPop(
    resolve: suspend () -> Unit,
    flush: suspend () -> Unit,
    onPop: () -> Unit,
) {
    resolve()
    try {
        flush()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Throwable) {
        // Best-effort flush: resolved edit stays durably queued if offline or transient error.
    }
    onPop()
}

@Composable
private fun NoteVersionCard(
    title: String,
    status: String,
    lines: List<NoteDiffLine>,
    emptyLabel: String,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Text(
                text = "$title · $status",
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
                color = colors.foreground,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 10.dp)
                    .semantics { heading() },
            )
            HorizontalDivider(color = colors.border, thickness = 0.5.dp)
            Column(modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
                if (lines.isEmpty()) {
                    Text(
                        text = emptyLabel,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                    )
                } else {
                    lines.forEach { line ->
                        val bg = when (line.kind) {
                            NoteDiffLineKind.ADDED -> colors.diffAddSurface
                            NoteDiffLineKind.REMOVED -> colors.diffRemoveSurface
                            NoteDiffLineKind.UNCHANGED -> colors.card
                        }
                        val prefix = when (line.kind) {
                            NoteDiffLineKind.ADDED -> "+ "
                            NoteDiffLineKind.REMOVED -> "− "
                            NoteDiffLineKind.UNCHANGED -> "  "
                        }
                        Text(
                            text = prefix + line.text.ifEmpty { " " },
                            style = GoatTokens.MonoStyle,
                            color = colors.foreground,
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(bg)
                                .padding(horizontal = 12.dp, vertical = 3.dp),
                        )
                    }
                }
            }
        }
    }
}
