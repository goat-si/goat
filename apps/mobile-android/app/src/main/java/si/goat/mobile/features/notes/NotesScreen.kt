package si.goat.mobile.features.notes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.DomainButton
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.designsystem.components.DomainEmptyState
import si.goat.mobile.designsystem.components.DomainHeader
import si.goat.mobile.designsystem.components.DomainTextField
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Notes index screen — RN `apps/mobile/src/features/notes/NotesRouteScreen.tsx` (Android card).
 * Hub picker, path-based Create note, empty state "No notes yet.", and Pinned / folder groups.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NotesDestination(
    coreClient: GoatCoreClient,
    /** The computers to list, or every paired one when null. */
    computers: Set<String>? = null,
) {
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val environments = if (computers == null) workspace.hosts else workspace.hosts.filter { it.id in computers }
    var indexState by rememberSaveable(stateSaver = NotesIndexSavedStateSaver) {
        mutableStateOf(NotesIndexSavedState())
    }
    val selectedEnvironment = environments.find { it.id == indexState.selectedEnvironmentId }
        ?: environments.firstOrNull()

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .imePadding(),
    ) {
        DomainHeader(
            title = stringResource(R.string.a8_notes_title),
            onBack = { navigator.goBack() },
            showBottomBorder = true,
        )
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 16.dp)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                text = stringResource(R.string.a8_notes_hub_subtitle),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            if (environments.isNotEmpty()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    environments.forEach { entry ->
                        val isSelected = entry.id == selectedEnvironment?.id
                        DomainButton(
                            label = entry.name,
                            tone = if (isSelected) DomainButtonTone.Primary else DomainButtonTone.Secondary,
                            onClick = {
                                if (entry.id != selectedEnvironment?.id) {
                                    indexState = NotesIndexSavedState(
                                        selectedEnvironmentId = entry.id,
                                        draftEnvironmentId = entry.id,
                                        draftPath = "",
                                        validationError = null,
                                    )
                                } else {
                                    indexState = indexState.copy(selectedEnvironmentId = entry.id)
                                }
                            },
                        )
                    }
                }
            }
            if (selectedEnvironment != null) {
                val activeEnvId = selectedEnvironment.id
                val matchesDraftEnv = indexState.draftEnvironmentId == null ||
                    indexState.draftEnvironmentId == activeEnvId
                val activePath = if (matchesDraftEnv) indexState.draftPath else ""
                val activeError = if (matchesDraftEnv) indexState.validationError else null
                key(activeEnvId) {
                    EnvironmentNotesSection(
                        coreClient = coreClient,
                        environmentId = activeEnvId,
                        hostOnline = selectedEnvironment.isOnline,
                        path = activePath,
                        onPathChange = { nextPath ->
                            indexState = indexState.copy(
                                draftEnvironmentId = activeEnvId,
                                draftPath = nextPath,
                            )
                        },
                        error = activeError,
                        onErrorChange = { nextError ->
                            indexState = indexState.copy(
                                draftEnvironmentId = activeEnvId,
                                validationError = nextError,
                            )
                        },
                    )
                }
            } else {
                DomainEmptyState(
                    title = stringResource(R.string.a8_notes_connect_hub_title),
                    message = stringResource(R.string.a8_notes_connect_hub_message),
                )
            }
            Spacer(Modifier.height(8.dp))
        }
    }
}

@Composable
private fun EnvironmentNotesSection(
    coreClient: GoatCoreClient,
    environmentId: String,
    hostOnline: Boolean,
    path: String,
    onPathChange: (String) -> Unit,
    error: String?,
    onErrorChange: (String?) -> Unit,
) {
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val outboxController = remember(coreClient) { NotesOutboxRegistry.controllerFor(coreClient) }
    val outbox by outboxController.rows.collectAsStateWithLifecycle()

    var feed by remember(environmentId) { mutableStateOf<NotesFeedSnapshot?>(null) }
    var feedError by remember(environmentId) { mutableStateOf<String?>(null) }
    var access by remember(environmentId) {
        mutableStateOf(
            NotesEnvironmentAccess(
                canWrite = true,
                connected = hostOnline,
                knownEnvironment = true,
            ),
        )
    }

    LaunchedEffect(coreClient, environmentId, hostOnline) {
        runCatching { outboxController.restore() }
            .onFailure { err -> onErrorChange(notesErrorMessage(err).resolve(context.resources)) }

        when (val accessResult = coreClient.loadNotesEnvironmentAccess(environmentId)) {
            is CoreValueResult.Success -> access = accessResult.value.copy(
                connected = accessResult.value.connected && hostOnline,
            )
            is CoreValueResult.Failure -> access = NotesEnvironmentAccess(
                canWrite = false,
                connected = false,
                knownEnvironment = true,
            )
        }

        when (val feedResult = coreClient.loadNotesFeed(environmentId)) {
            is CoreValueResult.Success -> {
                feed = feedResult.value
                feedError = null
            }
            is CoreValueResult.Failure -> {
                feed = null
                feedError = feedResult.message
            }
        }
    }

    // A delivered draft leaves the outbox before the list knows its note, so the list is read again.
    val waitingPaths = remember(outbox, environmentId) { outbox.filter { it.environmentId == environmentId }.mapTo(HashSet()) { it.path } }
    var seenWaiting by remember(environmentId) { mutableStateOf<Set<String>>(emptySet()) }
    LaunchedEffect(waitingPaths) {
        val delivered = seenWaiting - waitingPaths
        seenWaiting = waitingPaths
        if (delivered.isEmpty()) return@LaunchedEffect
        val read = coreClient.loadNotesFeed(environmentId)
        if (read is CoreValueResult.Success) {
            feed = read.value
            feedError = null
        }
    }

    val connected = access.connected
    val canWrite = canEditNoteDraft(access.canWrite, connected, access.knownEnvironment)
    val canOpenNote = navigator.canOpen(GoatRouteName.Note)
    val rows = remember(environmentId, feed, outbox) {
        noteListRows(environmentId, feed?.notes.orEmpty(), outbox)
    }

    fun createNote() {
        val canonical = validateNotePath(path)
        if (canonical == null) {
            onErrorChange(context.getString(R.string.a8_notes_invalid_path))
            return
        }
        if (rows.any { it.path == canonical }) {
            onErrorChange(context.getString(R.string.a8_notes_duplicate_path))
            return
        }
        onErrorChange(null)
        NotesCreateSession.markCreating(environmentId, canonical)
        navigator.navigate(GoatRoute.Note(environmentId = environmentId, path = canonical))
    }

    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (!connected) {
            GoatFeedbackBanner(
                message = stringResource(R.string.a8_notes_offline_banner),
                isWarning = true,
            )
        }
        if (canWrite) {
            if (canOpenNote) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    DomainTextField(
                        value = path,
                        onValueChange = onPathChange,
                        placeholder = stringResource(R.string.a8_notes_path_placeholder),
                        accessibilityLabel = stringResource(R.string.a8_notes_new_path_a11y),
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.None,
                            autoCorrectEnabled = false,
                        ),
                    )
                    DomainButton(
                        label = stringResource(R.string.a8_notes_create_note),
                        tone = DomainButtonTone.Secondary,
                        enabled = path.trim().isNotEmpty(),
                        onClick = ::createNote,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        } else {
            Text(
                text = stringResource(R.string.a8_notes_read_only),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }

        error?.let { message ->
            GoatFeedbackBanner(
                message = message,
                isDanger = true,
                onDismiss = { onErrorChange(null) },
            )
        }
        feedError?.let { message ->
            GoatFeedbackBanner(
                message = stringResource(R.string.a8_notes_feed_error_saved, message),
                isDanger = true,
            )
        }
        feed?.error?.let { message ->
            GoatFeedbackBanner(message = message, isDanger = true)
        }
        if (feed?.truncated == true) {
            Text(
                text = stringResource(R.string.a8_notes_partial_list),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }

        when {
            rows.isEmpty() && feed == null && feedError == null -> {
                NotesLoadingSkeleton()
            }
            rows.isEmpty() && feed != null -> {
                DomainEmptyState(
                    title = stringResource(R.string.a8_notes_empty_title),
                    message = stringResource(R.string.a8_notes_empty_message),
                )
            }
            else -> {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    rows.forEachIndexed { index, row ->
                        if (index == 0 || rows[index - 1].group != row.group) {
                            Text(
                                text = row.group.resolve(),
                                style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold),
                                color = colors.foreground,
                                modifier = Modifier
                                    .padding(top = if (index == 0) 0.dp else 4.dp)
                                    .semantics { heading() },
                            )
                        }
                        NoteListCard(
                            row = row,
                            onClick = if (canOpenNote) {
                                {
                                    navigator.navigate(
                                        GoatRoute.Note(environmentId = environmentId, path = row.path),
                                    )
                                }
                            } else {
                                null
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun NoteListCard(
    row: NoteListRow,
    onClick: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val syncLabel = noteSyncLabel(row.sync)?.resolve()
    val statusLabel = stringResource(localizeNoteStatus(row.status))
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .then(
                if (onClick != null) {
                    Modifier.clickable(role = Role.Button, onClick = onClick)
                } else {
                    Modifier
                },
            ),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = row.title,
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (row.preview.isNotBlank()) {
                Text(
                    text = row.preview,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = "$statusLabel · ${row.path}",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (syncLabel != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.padding(top = 2.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(6.dp)
                            .clip(CircleShape)
                            .background(
                                if (row.sync == NoteSyncState.CONFLICT) {
                                    colors.warning
                                } else {
                                    colors.foregroundMuted
                                },
                            ),
                    )
                    Text(
                        text = syncLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
private fun NotesLoadingSkeleton() {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(
            text = stringResource(R.string.a8_notes_connecting),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
        )
        repeat(3) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(76.dp)
                    .clip(RoundedCornerShape(GoatTokens.CardRadius))
                    .background(colors.groupedCard),
            )
        }
    }
}
