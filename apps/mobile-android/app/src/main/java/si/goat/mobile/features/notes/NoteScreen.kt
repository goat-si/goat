package si.goat.mobile.features.notes

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NoteDeleteOutcome
import si.goat.mobile.core.NoteDocumentItem
import si.goat.mobile.core.NoteOutboxRow
import si.goat.mobile.core.NoteOutboxState
import si.goat.mobile.core.NoteStatus
import si.goat.mobile.core.NotesEnvironmentAccess
import si.goat.mobile.features.domainkit.DomainButton
import si.goat.mobile.features.domainkit.DomainButtonTone
import si.goat.mobile.features.domainkit.DomainHeader
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Single note reader/editor screen — RN `apps/mobile/src/features/notes/NoteRouteScreen.tsx`.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NoteDestination(
    route: GoatRoute.Note,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val uriHandler = LocalUriHandler.current
    val workspace by coreClient.workspace.collectAsState()
    val outboxController = remember(coreClient) { NotesOutboxRegistry.controllerFor(coreClient) }
    val outboxRows by outboxController.rows.collectAsState()
    val outboxErrors by outboxController.errors.collectAsState()

    val environmentId = route.environmentId
    val path = route.path
    val row: NoteOutboxRow? = outboxRows.find { it.environmentId == environmentId && it.path == path }
    val hostOnline = workspace.hosts.find { it.id == environmentId }?.isOnline != false && !workspace.isOffline

    var access by remember(environmentId) {
        mutableStateOf(NotesEnvironmentAccess(canWrite = true, connected = hostOnline, knownEnvironment = true))
    }
    var note by remember(environmentId, path) { mutableStateOf(row?.current) }
    var editorState by rememberSaveable(
        environmentId,
        path,
        stateSaver = NoteEditorSavedStateSaver,
    ) {
        mutableStateOf(NoteEditorSavedState.initial(environmentId, path, row))
    }
    val createSessionMarker = remember(environmentId, path, editorState.createSessionMarker) {
        NotesCreateSession.consumeCreatingMarker(environmentId, path, editorState.createSessionMarker)
    }
    val isCreate = createSessionMarker != null
    var bodyField by remember(environmentId, path) {
        val text = editorState.body
        val start = editorState.selectionStart.coerceIn(0, text.length)
        val end = editorState.selectionEnd.coerceIn(0, text.length)
        mutableStateOf(TextFieldValue(text, TextRange(start, end)))
    }
    var saving by remember(environmentId, path) { mutableStateOf(false) }
    var deleting by remember(environmentId, path) { mutableStateOf(false) }
    var restored by remember(environmentId, path) { mutableStateOf(false) }
    var error by rememberSaveable(environmentId, path) { mutableStateOf<String?>(null) }
    var reloadNonce by remember(environmentId, path) { mutableIntStateOf(0) }
    var previousRow by remember(environmentId, path) { mutableStateOf<NoteOutboxRow?>(row) }
    var showUnsavedDialog by rememberSaveable(environmentId, path) { mutableStateOf(false) }
    var showDiscardDialog by rememberSaveable(environmentId, path) { mutableStateOf(false) }
    var showDeleteDialog by rememberSaveable(environmentId, path) { mutableStateOf(false) }
    val undoHistory = remember(environmentId, path) { NoteUndoHistory(editorState.body) }

    val hasSnapshot = editorState.hasSnapshot
    val status = editorState.status
    val editing = editorState.editing
    val showSourceInToolbar = editorState.showSourceInToolbar
    val dirty = editorState.dirty
    val busy = saving || deleting
    val connected = access.connected && hostOnline
    val canWrite = canEditNoteDraft(access.canWrite, connected, access.knownEnvironment)
    val canStart = access.canWrite && connected

    fun updateBody(next: TextFieldValue, markDirty: Boolean = false) {
        bodyField = next
        editorState = editorState.withBody(next.text, next.selection.start, next.selection.end, markDirty)
    }

    fun adopt(document: NoteDocumentItem) {
        note = document
        bodyField = TextFieldValue(document.body, TextRange(document.body.length))
        editorState = editorState.withDocument(document)
        undoHistory.reset(document.body)
    }

    LaunchedEffect(coreClient, environmentId, path) {
        runCatching { outboxController.restore() }
            .onSuccess {
                restored = true
                val restoredRow = outboxController.getSnapshot()
                    .find { it.environmentId == environmentId && it.path == path }
                if (restoredRow != null && !editorState.dirty && !editorState.editing) {
                    bodyField = TextFieldValue(restoredRow.body, TextRange(restoredRow.body.length))
                    editorState = editorState.withRestoredOutboxRow(restoredRow)
                    undoHistory.reset(restoredRow.body)
                }
            }
            .onFailure { err -> error = notesErrorMessage(err) }
    }

    LaunchedEffect(coreClient, environmentId, hostOnline) {
        when (val result = coreClient.loadNotesEnvironmentAccess(environmentId)) {
            is CoreValueResult.Success -> access = result.value
            is CoreValueResult.Failure -> access = NotesEnvironmentAccess(
                canWrite = false,
                connected = false,
                knownEnvironment = true,
            )
        }
    }

    LaunchedEffect(restored, connected, row, editing, saving, dirty, reloadNonce) {
        if (!restored || !connected || row != null || editing || saving || dirty) return@LaunchedEffect
        if (isCreate && note == null && reloadNonce == 0) return@LaunchedEffect
        when (val readResult = coreClient.readNote(environmentId, path)) {
            is CoreValueResult.Success -> {
                editorState = editorState.copy(savedSnapshotBody = null, savedSnapshotStatus = null)
                adopt(readResult.value)
                error = null
            }
            is CoreValueResult.Failure -> {
                if (!isCreate) error = readResult.message
            }
        }
    }

    LaunchedEffect(row, editing, dirty, saving) {
        val before = previousRow
        previousRow = row
        if (
            before?.state == NoteOutboxState.CONFLICT &&
            before.current != null &&
            row == null &&
            !editing &&
            !dirty &&
            !saving
        ) {
            adopt(before.current)
        }
    }

    fun requestBack() {
        if (saving) return
        if (dirty) {
            showUnsavedDialog = true
        } else {
            navigator.goBack()
        }
    }

    BackHandler(enabled = dirty || saving) { requestBack() }

    fun save(nextBody: String, nextStatus: NoteStatus) {
        if (!canWrite || deleting) return
        scope.launch {
            saving = true
            updateBody(TextFieldValue(nextBody, TextRange(nextBody.length)))
            editorState = editorState.copy(status = nextStatus)
            val edit = NoteEdit(
                environmentId = environmentId,
                path = path,
                body = nextBody,
                status = nextStatus,
                baseRevision = editorState.baseRevision,
                localUpdatedAt = System.currentTimeMillis(),
            )
            val continues = editorState.savedSnapshot
            val stored = runCatching { outboxController.enqueue(edit, continues) }
                .onSuccess { nextBase ->
                    editorState = editorState.copy(baseRevision = nextBase)
                }
                .onFailure { err ->
                    editorState = editorState.copy(dirty = true)
                    error = notesErrorMessage(err)
                }
                .isSuccess
            if (stored) {
                editorState = editorState.copy(
                    savedSnapshotBody = nextBody,
                    savedSnapshotStatus = nextStatus,
                )
                if (bodyField.text == nextBody && editorState.status == nextStatus) {
                    editorState = editorState.copy(dirty = false, editing = false)
                }
                error = null
                runCatching {
                    flushNotesOutbox(coreClient, environmentId) { access.canWrite && connected }
                }.onFailure { err -> error = notesErrorMessage(err) }
            }
            saving = false
        }
    }

    fun deleteTarget(target: NoteDocumentItem) {
        if (deleting) return
        if (editing || bodyField.text != target.body || status != target.status) {
            error = "This note has edits on this phone. Save or discard them before deleting."
            return
        }
        val hasDraft = outboxController.getSnapshot().any { it.environmentId == environmentId && it.path == path }
        if (hasDraft) {
            error = "This phone has edits for this note. Sync or discard them before deleting."
            return
        }
        scope.launch {
            deleting = true
            when (val result = coreClient.deleteNote(environmentId, target.path, target.revision)) {
                is CoreValueResult.Success -> when (val outcome = result.value) {
                    is NoteDeleteOutcome.Deleted -> navigator.goBack()
                    is NoteDeleteOutcome.Conflict -> {
                        adopt(outcome.current)
                        error = "This note changed on the hub. Review it, then delete it again if you still want to."
                    }
                }
                is CoreValueResult.Failure -> error = result.message
            }
            deleting = false
        }
    }

    val bodyAvailable = hasSnapshot || note != null || row != null || isCreate
    val support = remember(bodyField.text) { noteEditorSupport(bodyField.text) }
    val sourceReason = (support as? NoteEditorSupport.Source)?.reason
    val canDelete = canStart && restored && note != null && row == null && !editing && !dirty && !busy
    val canOpenConflict = navigator.canOpen(GoatRouteName.NoteConflict)
    val canOpenStartWork = navigator.canOpen(GoatRouteName.NoteStartWork)
    val syncText = when {
        saving -> "Saving on phone…"
        dirty -> "Unsaved edits"
        row != null -> noteSyncLabel(noteSyncState(row)).orEmpty()
        !restored -> "Loading saved edits…"
        isCreate && note == null -> "New note · save on phone to create"
        !bodyAvailable -> "Not loaded"
        !connected -> "Offline · showing last loaded note"
        else -> "Synced with hub"
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .imePadding(),
    ) {
        DomainHeader(
            title = note?.title ?: editorState.noteTitle ?: path,
            onBack = ::requestBack,
            showBottomBorder = true,
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 16.dp)
                .then(if (!editing) Modifier.navigationBarsPadding() else Modifier),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(
                text = syncText,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
            Text(
                text = path,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            error?.let { GoatFeedbackBanner(message = it, isDanger = true) }
            outboxErrors[environmentId]?.let { GoatFeedbackBanner(message = it, isDanger = true) }
            if (bodyAvailable && sourceReason != null && !editing) {
                Text(
                    text = sourceReason,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                DomainButton(
                    label = "Refresh / sync",
                    tone = DomainButtonTone.Secondary,
                    enabled = !busy && !dirty,
                    onClick = {
                        reloadNonce += 1
                        scope.launch {
                            runCatching {
                                flushNotesOutbox(coreClient, environmentId) { access.canWrite && connected }
                            }.onFailure { err -> error = notesErrorMessage(err) }
                        }
                    },
                )
                if (row != null) {
                    DomainButton(
                        label = "Discard saved edits",
                        tone = DomainButtonTone.Secondary,
                        enabled = !busy && row.inFlight == null,
                        onClick = { showDiscardDialog = true },
                    )
                }
                if (row?.state == NoteOutboxState.CONFLICT && canOpenConflict) {
                    DomainButton(
                        label = "Compare versions",
                        tone = DomainButtonTone.Primary,
                        onClick = {
                            navigator.navigate(
                                GoatRoute.NoteConflict(noteRouteParams(environmentId, path)),
                            )
                        },
                    )
                }
            }

            if (dirty && !editing) {
                DomainButton(
                    label = "Retry saving on phone",
                    tone = DomainButtonTone.Primary,
                    enabled = !saving && canWrite,
                    onClick = { save(bodyField.text, status) },
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            if (bodyAvailable) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    NoteStatus.entries.forEach { option ->
                        DomainButton(
                            label = localizeNoteStatus(option),
                            tone = if (status == option) DomainButtonTone.Primary else DomainButtonTone.Secondary,
                            enabled = canWrite && !busy && row?.state != NoteOutboxState.CONFLICT,
                            onClick = {
                                if (editing) {
                                    editorState = editorState.copy(status = option, dirty = true)
                                } else {
                                    save(bodyField.text, option)
                                }
                            },
                        )
                    }
                }
                if (editing) {
                    if (showSourceInToolbar) {
                        NoteMarkdownEditor(
                            value = bodyField,
                            onValueChange = { next ->
                                val textChanged = next.text != bodyField.text
                                if (textChanged) {
                                    undoHistory.record(next.text)
                                }
                                updateBody(next, markDirty = textChanged)
                            },
                            enabled = canWrite && !saving && restored && row?.state != NoteOutboxState.CONFLICT,
                        )
                    } else {
                        NoteMarkdownReader(
                            body = bodyField.text,
                            checkboxesEnabled = false,
                            onToggleCheckbox = {},
                            onOpenLink = {},
                        )
                    }
                    DomainButton(
                        label = if (saving) "Saving…" else "Save on phone",
                        tone = DomainButtonTone.Primary,
                        enabled = canWrite && !saving && restored,
                        onClick = { save(bodyField.text, status) },
                        modifier = Modifier.fillMaxWidth(),
                    )
                } else {
                    NoteMarkdownReader(
                        body = bodyField.text,
                        checkboxesEnabled = canWrite && !busy && row?.state != NoteOutboxState.CONFLICT,
                        onToggleCheckbox = { slot ->
                            val parsed = parseNoteCheckboxes(bodyField.text)
                            val updated = toggleNoteCheckbox(bodyField.text, slot.offset, parsed)
                            if (updated != bodyField.text) {
                                save(updated, status)
                            }
                        },
                        onOpenLink = { href ->
                            val filePath = resolveNoteFilePath(path, href)
                            if (filePath != null) {
                                scope.launch {
                                    when (val minted = coreClient.mintNoteFileUrl(environmentId, filePath, "attachment")) {
                                        is CoreValueResult.Success -> {
                                            runCatching { uriHandler.openUri(minted.value.url) }
                                                .onSuccess { error = null }
                                                .onFailure { err -> error = err.message ?: "Could not open file" }
                                        }
                                        is CoreValueResult.Failure -> error = minted.message
                                    }
                                }
                            } else if (href.startsWith("http://", ignoreCase = true) || href.startsWith("https://", ignoreCase = true)) {
                                runCatching { uriHandler.openUri(href) }
                                    .onFailure { err -> error = err.message ?: "Could not open file" }
                            }
                        },
                    )
                    DomainButton(
                        label = "Edit markdown",
                        tone = DomainButtonTone.Secondary,
                        enabled = canWrite && !busy && row?.state != NoteOutboxState.CONFLICT,
                        onClick = {
                            editorState = editorState.copy(
                                baseRevision = row?.baseRevision ?: note?.revision ?: editorState.baseRevision,
                                showSourceInToolbar = true,
                                editing = true,
                            )
                            undoHistory.reset(bodyField.text)
                        },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }

                if (canOpenStartWork) {
                    DomainButton(
                        label = "Start work from this note",
                        tone = DomainButtonTone.Primary,
                        enabled = canStart && note != null && row == null && !editing && !busy && !dirty,
                        onClick = {
                            navigator.navigate(
                                GoatRoute.NoteStartWork(noteRouteParams(environmentId, path)),
                            )
                        },
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                DomainButton(
                    label = if (deleting) "Deleting…" else "Delete note",
                    tone = DomainButtonTone.Destructive,
                    enabled = canDelete,
                    onClick = { if (note != null) showDeleteDialog = true },
                    modifier = Modifier.fillMaxWidth(),
                )
                val links = note?.threads ?: row?.current?.threads.orEmpty()
                links.forEach { link ->
                    NoteLinkedThreadCard(
                        environmentId = environmentId,
                        link = link,
                        hosts = workspace.hosts,
                        threads = workspace.threads,
                    )
                }
            } else if (connected && error == null) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(160.dp)
                        .clip(RoundedCornerShape(GoatTokens.CardRadius))
                        .background(colors.groupedCard),
                )
            } else {
                Text(
                    text = "Connect to the hub to open this note.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            Spacer(Modifier.height(8.dp))
        }

        if (editing && bodyAvailable) {
            Box(Modifier.navigationBarsPadding()) {
                NoteEditorToolbar(
                    showSource = showSourceInToolbar,
                    disabled = !canWrite || busy || row?.state == NoteOutboxState.CONFLICT,
                    canUndo = undoHistory.canUndo,
                    canRedo = undoHistory.canRedo,
                    saveLabel = if (dirty || (isCreate && note == null && row == null)) {
                        if (saving) "Saving…" else "Save on phone"
                    } else {
                        null
                    },
                    saveDisabled = !canWrite || saving || !restored,
                    onFormat = { command ->
                        val edited = applyNoteFormatCommand(
                            text = bodyField.text,
                            selectionStart = bodyField.selection.min,
                            selectionEnd = bodyField.selection.max,
                            command = command,
                        )
                        undoHistory.record(edited.text)
                        updateBody(TextFieldValue(edited.text, TextRange(edited.cursor)), markDirty = true)
                    },
                    onUndo = {
                        undoHistory.undo()?.let { prev ->
                            updateBody(TextFieldValue(prev, TextRange(prev.length)), markDirty = true)
                        }
                    },
                    onRedo = {
                        undoHistory.redo()?.let { next ->
                            updateBody(TextFieldValue(next, TextRange(next.length)), markDirty = true)
                        }
                    },
                    onToggleSource = {
                        editorState = editorState.copy(showSourceInToolbar = !showSourceInToolbar)
                    },
                    onSave = { save(bodyField.text, status) },
                    onHideKeyboard = {
                        keyboard?.hide()
                        if (!dirty && !saving) editorState = editorState.copy(editing = false)
                    },
                )
            }
        }
    }

    NoteScreenDialogs(
        showUnsavedDialog = showUnsavedDialog,
        showDiscardDialog = showDiscardDialog,
        showDeleteDialog = showDeleteDialog,
        row = row,
        note = note,
        onDismissUnsaved = { showUnsavedDialog = false },
        onDiscardUnsaved = {
            showUnsavedDialog = false
            editorState = editorState.copy(dirty = false)
            navigator.goBack()
        },
        onDismissDiscardDraft = { showDiscardDialog = false },
        onConfirmDiscardDraft = { targetVersion ->
            showDiscardDialog = false
            scope.launch {
                runCatching { outboxController.discard(environmentId, path, targetVersion) }
                    .onSuccess { removed ->
                        if (removed) navigator.goBack()
                        else error = "The draft changed or started syncing. Review it before discarding."
                    }
                    .onFailure { err -> error = notesErrorMessage(err) }
            }
        },
        onDismissDelete = { showDeleteDialog = false },
        onConfirmDelete = { target ->
            showDeleteDialog = false
            deleteTarget(target)
        },
    )
}
