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
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.DomainButton
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.designsystem.components.DomainHeader
import si.goat.mobile.features.richcontent.media.AttachmentFileViewer
import si.goat.mobile.features.richcontent.media.ExternalViewerOpenResult
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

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
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val uriHandler = LocalUriHandler.current
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val outboxController = remember(coreClient) { NotesOutboxRegistry.controllerFor(coreClient) }
    val outboxRows by outboxController.rows.collectAsStateWithLifecycle()
    val outboxErrors by outboxController.errors.collectAsStateWithLifecycle()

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
    var autosaving by remember(environmentId, path) { mutableStateOf(false) }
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
    val blockingSave = saving && !autosaving
    val busy = blockingSave || deleting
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
            .onFailure { err -> error = notesErrorMessage(err).resolve(context.resources) }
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

    fun save(nextBody: String, nextStatus: NoteStatus, exitEditMode: Boolean = true) {
        if (!canWrite || deleting || saving) return
        val isAuto = !exitEditMode
        saving = true
        autosaving = isAuto
        scope.launch {
            try {
                if (exitEditMode) {
                    updateBody(TextFieldValue(nextBody, TextRange(nextBody.length)))
                }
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
                        error = notesErrorMessage(err).resolve(context.resources)
                    }
                    .isSuccess
                if (stored) {
                    editorState = editorState.copy(
                        savedSnapshotBody = nextBody,
                        savedSnapshotStatus = nextStatus,
                    )
                    if (bodyField.text == nextBody && editorState.status == nextStatus) {
                        editorState = if (exitEditMode) {
                            editorState.copy(dirty = false, editing = false)
                        } else {
                            editorState.copy(dirty = false)
                        }
                    }
                    error = null
                    runCatching {
                        flushNotesOutbox(coreClient, environmentId) { access.canWrite && connected }
                    }.onFailure { err -> error = notesErrorMessage(err).resolve(context.resources) }
                }
            } finally {
                saving = false
                autosaving = false
            }
        }
    }

    LaunchedEffect(
        editing,
        dirty,
        bodyField.text,
        status,
        canWrite,
        restored,
        saving,
        deleting,
        row?.state,
    ) {
        if (!shouldTriggerNoteAutosave(editing, dirty, canWrite, restored, saving, deleting, row?.state == NoteOutboxState.CONFLICT)) {
            return@LaunchedEffect
        }
        delay(NOTE_AUTOSAVE_DEBOUNCE_MS)
        if (shouldTriggerNoteAutosave(editing, dirty, canWrite, restored, saving, deleting, row?.state == NoteOutboxState.CONFLICT)) {
            save(bodyField.text, status, exitEditMode = false)
        }
    }

    fun deleteTarget(target: NoteDocumentItem) {
        if (deleting) return
        if (editing || bodyField.text != target.body || status != target.status) {
            error = context.getString(R.string.a8_notes_delete_has_local_edits)
            return
        }
        val hasDraft = outboxController.getSnapshot().any { it.environmentId == environmentId && it.path == path }
        if (hasDraft) {
            error = context.getString(R.string.a8_notes_delete_has_outbox_edits)
            return
        }
        scope.launch {
            deleting = true
            when (val result = coreClient.deleteNote(environmentId, target.path, target.revision)) {
                is CoreValueResult.Success -> when (val outcome = result.value) {
                    is NoteDeleteOutcome.Deleted -> navigator.goBack()
                    is NoteDeleteOutcome.Conflict -> {
                        adopt(outcome.current)
                        error = context.getString(R.string.a8_notes_delete_conflict)
                    }
                }
                is CoreValueResult.Failure -> error = result.message
            }
            deleting = false
        }
    }

    val bodyAvailable = hasSnapshot || note != null || row != null || isCreate
    val support = remember(bodyField.text) { noteEditorSupport(bodyField.text) }
    val sourceReason = (support as? NoteEditorSupport.Source)?.reason?.resolve()
    val canDelete = canStart && restored && note != null && row == null && !editing && !dirty && !busy
    val canOpenConflict = navigator.canOpen(GoatRouteName.NoteConflict)
    val canOpenStartWork = navigator.canOpen(GoatRouteName.NoteStartWork)
    val syncText = when {
        saving -> stringResource(R.string.a8_notes_sync_saving_on_phone)
        dirty -> stringResource(R.string.a8_notes_sync_unsaved)
        row != null -> noteSyncLabel(noteSyncState(row))?.resolve().orEmpty()
        !restored -> stringResource(R.string.a8_notes_sync_loading_saved)
        isCreate && note == null -> stringResource(R.string.a8_notes_sync_new_note)
        !bodyAvailable -> stringResource(R.string.a8_notes_sync_not_loaded)
        !connected -> stringResource(R.string.a8_notes_sync_offline_last_loaded)
        else -> stringResource(R.string.a8_notes_sync_synced)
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
            outboxErrors[environmentId]?.let { GoatFeedbackBanner(message = it.resolve(), isDanger = true) }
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
                    label = stringResource(R.string.a8_notes_refresh_sync),
                    tone = DomainButtonTone.Secondary,
                    enabled = !busy && !dirty,
                    onClick = {
                        reloadNonce += 1
                        scope.launch {
                            runCatching {
                                flushNotesOutbox(coreClient, environmentId) { access.canWrite && connected }
                            }.onFailure { err -> error = notesErrorMessage(err).resolve(context.resources) }
                        }
                    },
                )
                if (row != null) {
                    DomainButton(
                        label = stringResource(R.string.a8_notes_discard_saved_edits),
                        tone = DomainButtonTone.Secondary,
                        enabled = !busy && row.inFlight == null,
                        onClick = { showDiscardDialog = true },
                    )
                }
                if (row?.state == NoteOutboxState.CONFLICT && canOpenConflict) {
                    DomainButton(
                        label = stringResource(R.string.a8_notes_compare_versions),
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
                    label = stringResource(R.string.a8_notes_retry_saving),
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
                            label = stringResource(localizeNoteStatus(option)),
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
                            enabled = isNoteEditorInputEnabled(
                                canWrite = canWrite,
                                saving = saving,
                                autosaving = autosaving,
                                deleting = deleting,
                                restored = restored,
                                hasConflict = row?.state == NoteOutboxState.CONFLICT,
                            ),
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
                        label = stringResource(if (saving) R.string.a8_notes_saving else R.string.a8_notes_save_on_phone),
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
                                            val mintedUrl = minted.value.url.trim()
                                            if (mintedUrl.startsWith("/")) {
                                                val downloadEnvId = resolveNoteAssetDownloadEnvId(
                                                    environmentId = environmentId,
                                                    catalog = coreClient.newTaskCatalog.value,
                                                )
                                                when (val downloaded = coreClient.fetchMediaBytes(downloadEnvId, mintedUrl)) {
                                                    is CoreValueResult.Success -> {
                                                        val fileName = filePath.substringAfterLast('/').ifBlank { "attachment" }
                                                        val opened = AttachmentFileViewer.openBytesInFileViewer(
                                                            context = context,
                                                            fileName = fileName,
                                                            mimeType = downloaded.value.mimeType,
                                                            bytes = downloaded.value.bytes,
                                                        )
                                                        when (opened) {
                                                            ExternalViewerOpenResult.Opened -> error = null
                                                            is ExternalViewerOpenResult.NoHandler -> error = opened.message
                                                            is ExternalViewerOpenResult.Failed -> error = opened.message
                                                        }
                                                    }
                                                    is CoreValueResult.Failure -> error = downloaded.message
                                                }
                                            } else if (
                                                mintedUrl.startsWith("http://", ignoreCase = true) ||
                                                mintedUrl.startsWith("https://", ignoreCase = true)
                                            ) {
                                                runCatching { uriHandler.openUri(mintedUrl) }
                                                    .onSuccess { error = null }
                                                    .onFailure { err -> error = err.message ?: context.getString(R.string.a8_notes_err_could_not_open_file) }
                                            } else {
                                                error = context.getString(R.string.a8_notes_err_could_not_open_file)
                                            }
                                        }
                                        is CoreValueResult.Failure -> error = minted.message
                                    }
                                }
                            } else if (href.startsWith("http://", ignoreCase = true) || href.startsWith("https://", ignoreCase = true)) {
                                runCatching { uriHandler.openUri(href) }
                                    .onFailure { err -> error = err.message ?: context.getString(R.string.a8_notes_err_could_not_open_file) }
                            }
                        },
                    )
                    DomainButton(
                        label = stringResource(R.string.a8_notes_edit_markdown),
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
                        label = stringResource(R.string.a8_notes_start_work_from_note),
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
                    label = stringResource(if (deleting) R.string.a8_notes_deleting else R.string.a8_notes_delete_note),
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
                    text = stringResource(R.string.a8_notes_connect_to_open),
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
                        stringResource(if (saving) R.string.a8_notes_saving else R.string.a8_notes_save_on_phone)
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
                        else error = context.getString(R.string.a8_notes_discard_changed)
                    }
                    .onFailure { err -> error = notesErrorMessage(err).resolve(context.resources) }
            }
        },
        onDismissDelete = { showDeleteDialog = false },
        onConfirmDelete = { target ->
            showDeleteDialog = false
            deleteTarget(target)
        },
    )
}

internal const val NOTE_AUTOSAVE_DEBOUNCE_MS: Long = 1_500L

/** Guard for debounced in-editor autosave (S1-P1-19). */
internal fun shouldTriggerNoteAutosave(
    editing: Boolean,
    dirty: Boolean,
    canWrite: Boolean,
    restored: Boolean,
    saving: Boolean,
    deleting: Boolean,
    hasConflict: Boolean,
): Boolean = editing && dirty && canWrite && restored && !saving && !deleting && !hasConflict

/**
 * Keeps `NoteMarkdownEditor` interactive during background debounced autosave so Android never
 * tears down `TextInputSession` / Korean IME composition mid-typing (C-Gate P1 #1).
 */
internal fun isNoteEditorInputEnabled(
    canWrite: Boolean,
    saving: Boolean,
    autosaving: Boolean,
    deleting: Boolean,
    restored: Boolean,
    hasConflict: Boolean,
): Boolean = canWrite && !deleting && !(saving && !autosaving) && restored && !hasConflict

/**
 * Resolves the paired transport hub environment ID for Pen HTTP `/api/assets/...` downloads when
 * [environmentId] is a fleet-relayed peer (host serves remote-minted assets from its hub).
 */
internal fun resolveNoteAssetDownloadEnvId(
    environmentId: String,
    catalog: si.goat.mobile.core.models.NewTaskCatalog,
): String = catalog.environments
    .firstOrNull { it.environmentId == environmentId }
    ?.fleet
    ?.transportEnvironmentId
    ?.takeIf { it.isNotBlank() }
    ?: environmentId
