package si.goat.mobile.features.threads.newtask

import si.goat.mobile.designsystem.components.ownsKeyboard
import si.goat.mobile.features.threads.detail.DesktopTarget
import si.goat.mobile.features.threads.composer.MentionPicksStore
import si.goat.mobile.features.threads.agents.TriggerCandidate
import si.goat.mobile.features.threads.agents.ComposerSkillZones
import si.goat.mobile.core.ffi.RustSkillContext
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.features.threads.composer.rememberMentionLabels
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import android.net.Uri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.features.usage.ProviderSlashCommandParser
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.MoveToInbox
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NEW_TASK_PLAN_MODE_ENABLED
import si.goat.mobile.core.models.NewTaskInteractionMode
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
import si.goat.mobile.designsystem.components.rememberComposerLineFit
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.features.adaptive.adaptiveComposerInput
import si.goat.mobile.features.adaptive.goatChatColumn
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.overlay.wave11fDictationTranscriber
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuButton
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.features.threads.detail.ThreadComposerPopover
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.designsystem.l10n.appCopy
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

/**
 * Floating draft composer capsule matching RN `Thread--new-thread-draft` (`W5-P0-9`):
 * `+`, `$`/`@`/`/` floating trigger popover, borderless field, voice dictation trigger,
 * `ComposerCompactModelTrigger`, and primary Send action.
 */
@Composable
internal fun NewTaskDraftComposerBar(
    requestId: String,
    environmentId: String,
    coreClient: GoatCoreClient,
    text: String,
    attachments: List<ComposerAttachment>,
    submitting: Boolean,
    connected: Boolean,
    canSend: Boolean,
    sendBlockedReason: String?,
    selection: ComposerSelection,
    model: ComposerModelOption?,
    hasModels: Boolean,
    onTextChange: (String) -> Unit,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int,
    onRemoveAttachment: (String) -> Unit,
    onOpenAttachment: ((ComposerAttachment) -> Unit)? = null,
    onOpenModelPicker: () -> Unit,
    onSend: () -> Unit,
    isFleetTarget: Boolean = false,
    uploadEnvironmentId: String = environmentId,
    draftCwd: String? = null,
    onStageContextRecord: ((ComposerContextWireRecord) -> Unit)? = null,
    onSetInteractionMode: ((NewTaskInteractionMode) -> Unit)? = null,
    onPasteImageUris: ((List<Uri>) -> Unit)? = null,
    voiceTranscriber: VoiceTranscriber? = remember(coreClient) {
        wave11fDictationTranscriber(coreClient, wave11fServicesFor(coreClient))
    },
) {
    val tr = appCopy()
    // The text the field holds and the caret in it, as the field reports them.
    var fieldText by remember(requestId) { mutableStateOf(text) }
    var caret by remember(requestId) { mutableIntStateOf(text.length) }
    var externalRevision by remember(requestId) { mutableLongStateOf(0L) }
    var dismissedTriggerKey by remember(requestId) { mutableStateOf<String?>(null) }
    val lineFit = rememberComposerLineFit()
    val mentionLabels = rememberMentionLabels()

    // Text that did not come from the field, such as a restored draft, puts the field's caret at its end.
    LaunchedEffect(text) {
        if (text != fieldText) {
            fieldText = text
            caret = text.length
        }
    }
    val cursor = if (text == fieldText) caret.coerceIn(0, text.length) else text.length

    val dictationActive = voiceTranscriber != null && isNewTaskDictationActive(requestId)
    val expanded = attachments.isNotEmpty() || dictationActive || lineFit.needsSeveralLines(text, mentionLabels)

    val detectedTrigger = remember(text, cursor, submitting) {
        if (submitting) null else NewTaskTriggerSupport.detectTrigger(text, cursor)
    }
    val triggerKey = detectedTrigger?.let { "${it.kind}:${it.rangeStart}:${it.query}" }
    if (triggerKey != dismissedTriggerKey && triggerKey == null) {
        dismissedTriggerKey = null
    }
    val activeTrigger = if (triggerKey != null && triggerKey == dismissedTriggerKey) null else detectedTrigger
    val mentionQuery = remember(activeTrigger) {
        if (activeTrigger?.kind == ComposerTriggerKind.PATH) {
            ComposerTriggerMenuLogic.parseMentionQuery(activeTrigger.query)
        } else {
            null
        }
    }

    var skills by remember(environmentId, draftCwd) { mutableStateOf<List<TriggerCandidate>>(emptyList()) }
    var files by remember(environmentId, draftCwd) { mutableStateOf<List<String>>(emptyList()) }
    var apps by remember(environmentId) { mutableStateOf<List<DesktopTarget>>(emptyList()) }
    var threads by remember(environmentId) { mutableStateOf<List<NewTaskTriggerSupport.ThreadCandidate>>(emptyList()) }
    var pullRequests by remember(environmentId, draftCwd) { mutableStateOf<List<NewTaskTriggerSupport.PullRequestOption>>(emptyList()) }
    var cuaUnavailableReason by remember(environmentId) { mutableStateOf<String?>(null) }
    var triggerLoading by remember(requestId) { mutableStateOf(false) }

    val context = LocalContext.current
    remember(context) { MentionPicksStore.attach(context) }
    val typesMention = mentionQuery != null && mentionQuery.kind == null && mentionQuery.text.isNotBlank()
    val offersRecentSkills = mentionQuery != null && MentionPicksStore.usage().any { it.id.startsWith("skill:") }
    val needsSkills = activeTrigger?.kind == ComposerTriggerKind.SKILL ||
        typesMention || offersRecentSkills ||
        activeTrigger?.kind == ComposerTriggerKind.SLASH_COMMAND ||
        mentionQuery?.kind == MentionKind.SKILL
    LaunchedEffect(needsSkills, environmentId, uploadEnvironmentId, isFleetTarget, draftCwd, connected) {
        if (!needsSkills || !connected) return@LaunchedEffect
        triggerLoading = skills.isEmpty()
        skills = NewTaskTriggerSupport.loadSkillsCached(
            coreClient = coreClient,
            environmentId = environmentId,
            cwd = draftCwd,
            uploadEnvironmentId = uploadEnvironmentId,
            isFleetTarget = isFleetTarget,
        )
        triggerLoading = false
    }

    val needsCuaPermissions = activeTrigger?.kind == ComposerTriggerKind.PATH &&
        (mentionQuery?.kind == null || mentionQuery.kind == MentionKind.CAPABILITY)
    LaunchedEffect(needsCuaPermissions, environmentId, uploadEnvironmentId, isFleetTarget, connected) {
        if (!needsCuaPermissions || !connected) return@LaunchedEffect
        cuaUnavailableReason = NewTaskTriggerSupport.fetchComputerUseUnavailableReason(
            coreClient = coreClient,
            environmentId = environmentId,
            uploadEnvironmentId = uploadEnvironmentId,
            isFleetTarget = isFleetTarget,
        )
    }

    val needsApps = typesMention || mentionQuery?.kind == MentionKind.APP || mentionQuery?.kind == MentionKind.WINDOW
    LaunchedEffect(needsApps, environmentId, uploadEnvironmentId, isFleetTarget, connected) {
        if (!needsApps || !connected) return@LaunchedEffect
        triggerLoading = apps.isEmpty()
        apps = NewTaskTriggerSupport.fetchDesktopApps(
            coreClient = coreClient,
            environmentId = environmentId,
            uploadEnvironmentId = uploadEnvironmentId,
            isFleetTarget = isFleetTarget,
        )
        triggerLoading = false
    }

    val needsFiles = mentionQuery?.kind == MentionKind.FILE ||
        (activeTrigger?.kind == ComposerTriggerKind.PATH && mentionQuery?.kind == null && mentionQuery?.text.orEmpty().length >= 2)
    LaunchedEffect(needsFiles, mentionQuery?.text, environmentId, uploadEnvironmentId, isFleetTarget, draftCwd, connected) {
        if (!needsFiles || !connected) return@LaunchedEffect
        val q = mentionQuery?.text.orEmpty()
        triggerLoading = files.isEmpty()
        files = NewTaskTriggerSupport.searchWorkspaceEntries(
            coreClient = coreClient,
            environmentId = environmentId,
            uploadEnvironmentId = uploadEnvironmentId,
            isFleetTarget = isFleetTarget,
            draftCwd = draftCwd,
            query = q,
            limit = 20,
        )
        triggerLoading = false
    }

    val needsThreads = typesMention || mentionQuery?.kind == MentionKind.THREAD
    LaunchedEffect(needsThreads, mentionQuery?.text, environmentId) {
        if (!needsThreads) return@LaunchedEffect
        triggerLoading = threads.isEmpty()
        threads = NewTaskTriggerSupport.searchThreadsForMention(coreClient, environmentId, mentionQuery?.text.orEmpty())
        triggerLoading = false
    }

    val pullRequestQuery = activeTrigger?.takeIf { it.kind == ComposerTriggerKind.PULL_REQUEST }?.query
    LaunchedEffect(pullRequestQuery, environmentId, draftCwd, connected) {
        if (pullRequestQuery == null || !connected) return@LaunchedEffect
        triggerLoading = true
        try {
            // Each search asks the forge, so wait for a pause in typing.
            delay(PULL_REQUEST_SEARCH_DELAY_MS)
            pullRequests = NewTaskTriggerSupport.searchPullRequests(coreClient, environmentId, draftCwd, pullRequestQuery)
        } finally {
            triggerLoading = false
        }
    }

    val providerCatalogVersion by ProviderSlashCommandParser.version.collectAsStateWithLifecycle()
    val providerCatalog = remember(providerCatalogVersion, environmentId, selection.providerInstanceId, selection.modelId, draftCwd) {
        ProviderSlashCommandParser.resolveFor(environmentId, selection.providerInstanceId, selection.modelId, draftCwd)
    }

    val popoverState = remember(
        activeTrigger,
        pullRequests,
        providerCatalog,
        skills,
        files,
        apps,
        threads,
        cuaUnavailableReason,
        triggerLoading,
    ) {
        NewTaskTriggerSupport.buildPopoverState(
            trigger = activeTrigger,
            skills = skills + ComposerSkillZones.candidates(emptyList(), providerCatalog.skills),
            files = files,
            apps = apps,
            threads = threads,
            computerUseUnavailableReason = cuaUnavailableReason,
            offersPlanMode = NEW_TASK_PLAN_MODE_ENABLED,
            loading = triggerLoading,
            pullRequests = pullRequests,
            providerCommands = providerCatalog.slashCommands,
            providerDriver = providerCatalog.driver,
            place = RustSkillContext(providerCatalog.driver ?: selection.providerInstanceId, MentionPicksStore.usage(), System.currentTimeMillis()),
            recentIds = MentionPicksStore.recentIds(),
        )
    }

    // Drafts have no saved thread persistence toggle; keep file capability queries real while hiding Persistence mode.
    val draftAttachHostCalls = remember(coreClient) {
        object : ComposerAttachHostCalls by coreClient {
            override suspend fun getThreadPersistenceState(threadId: String): CoreValueResult<ThreadPersistenceState> =
                CoreValueResult.Success(ThreadPersistenceState(supported = false, enabled = false, disabled = true))
        }
    }

    Column(
        modifier = Modifier
            .ownsKeyboard()
            .goatChatColumn()
            .padding(top = 4.dp, bottom = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (popoverState != null && popoverState.isVisible && activeTrigger != null) {
            ThreadComposerPopover(
                state = popoverState,
                onSelect = { row ->
                    MentionPicksStore.record(row.id)
                    when (row.action) {
                        ComposerTriggerAction.OPEN_MODEL_PICKER -> {
                            val (nextText, nextCursor) = ComposerTriggerMenuLogic.replaceTrigger(
                                text = text,
                                trigger = activeTrigger,
                                insert = "",
                                trailingSpace = false,
                            )
                            caret = nextCursor
                            fieldText = nextText
                            externalRevision += 1L
                            onTextChange(nextText)
                            onOpenModelPicker()
                        }
                        ComposerTriggerAction.SET_PLAN_MODE -> {
                            val (nextText, nextCursor) = ComposerTriggerMenuLogic.replaceTrigger(text, activeTrigger, "", trailingSpace = false)
                            caret = nextCursor
                            fieldText = nextText
                            externalRevision += 1L
                            onTextChange(nextText)
                            onSetInteractionMode?.invoke(NewTaskInteractionMode.PLAN)
                        }
                        ComposerTriggerAction.SET_DEFAULT_MODE -> {
                            val (nextText, nextCursor) = ComposerTriggerMenuLogic.replaceTrigger(text, activeTrigger, "", trailingSpace = false)
                            caret = nextCursor
                            fieldText = nextText
                            externalRevision += 1L
                            onTextChange(nextText)
                            onSetInteractionMode?.invoke(NewTaskInteractionMode.DEFAULT)
                        }
                        else -> {
                            NewTaskTriggerSupport.buildContextRecordForSelection(row, apps, threads)?.let { record ->
                                onStageContextRecord?.invoke(record)
                            }
                            val (nextText, nextCursor) = ComposerTriggerMenuLogic.replaceTrigger(
                                text = text,
                                trigger = activeTrigger,
                                insert = row.insertText,
                                trailingSpace = !row.keepsMenuOpen,
                            )
                            caret = nextCursor
                            fieldText = nextText
                            externalRevision += 1L
                            dismissedTriggerKey = null
                            onTextChange(nextText)
                        }
                    }
                },
                onDismiss = { dismissedTriggerKey = triggerKey },
            )
        }

        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = GoatLayout.ComposerScreenInset),
        ) {
            GoatComposerCapsule(
                modifier = Modifier.fillMaxWidth(),
                expanded = expanded,
                leading = {
                    ComposerAttachmentMenuButton(
                        threadId = "draft:$requestId",
                        environmentId = uploadEnvironmentId,
                        coreClient = coreClient,
                        existingAttachmentCount = attachments.size,
                        onAttachmentsAdded = onAttachmentsAdded,
                        disabled = submitting,
                        isDraft = true,
                        hostCalls = draftAttachHostCalls,
                    )
                },
                accessory = if (attachments.isEmpty()) {
                    null
                } else {
                    {
                        Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)) {
                            ComposerAttachmentStrip(
                                attachments = attachments,
                                onRemove = { id -> if (!submitting) onRemoveAttachment(id) },
                                onOpen = onOpenAttachment,
                                canRemove = !submitting,
                            )
                        }
                    }
                },
                field = {
                    GoatComposerFieldText(
                        value = text,
                        visualTransformation = mentionLabels,
                        reviseEdit = ComposerMentionLinks::keepWhole,
                        onValueChange = { updated ->
                            fieldText = updated
                            dismissedTriggerKey = null
                            onTextChange(updated)
                        },
                        onSelectionChange = { caret = it },
                        placeholder = stringResource(R.string.b29_composer_ask_anything),
                        enabled = !submitting,
                        externalRevision = externalRevision,
                        resetKey = requestId,
                        onPasteImageUris = onPasteImageUris.takeIf { !submitting },
                        onTextLayout = { lineFit.onTextLayout(it, expanded) },
                        modifier = Modifier.adaptiveComposerInput(),
                    )
                },
                rail = if (!hasModels && voiceTranscriber == null) {
                    null
                } else {
                    {
                        if (hasModels && !dictationActive) {
                            ComposerCompactModelTrigger(
                                selection = selection,
                                model = model,
                                enabled = !submitting,
                                onClick = onOpenModelPicker,
                                modifier = Modifier.weight(1f, fill = false),
                                expanded = expanded,
                            )
                        }
                        if (voiceTranscriber != null) {
                            NewTaskDictationControl(
                                requestId = requestId,
                                transcriber = voiceTranscriber,
                                draftText = text,
                                disabled = submitting,
                                caret = cursor,
                                onDraftChange = { updated, next ->
                                    caret = next
                                    fieldText = updated
                                    externalRevision += 1L
                                    onTextChange(updated)
                                },
                                onSend = { if (canSend) onSend() },
                            )
                        }
                    }
                },
                action = {
                    val deferred = isNewTaskDeliveryDeferred(isFleetTarget = isFleetTarget, connected = connected)
                    GoatComposerSendButton(
                        canSend = canSend && !dictationActive,
                        isRunning = false,
                        onSend = onSend,
                        onStop = {},
                        sendContentDescription = sendBlockedReason ?: if (deferred) tr("Queue message") else tr("Send message"),
                        sendIcon = if (deferred) Icons.Rounded.MoveToInbox else Icons.Rounded.ArrowUpward,
                    )
                },
            )
        }
    }
}

private const val PULL_REQUEST_SEARCH_DELAY_MS = 200L

/** RN NewTaskWorkspaceIcon (NewTaskWorkspaceIcon.tsx): folder for Local, folder + mini branch badge for worktree. */
@Composable
internal fun NewTaskWorkspaceIcon(mode: NewTaskWorkspaceMode, worktreePath: String?, tint: Color) {
    if (mode == NewTaskWorkspaceMode.LOCAL && worktreePath == null) {
        Icon(Icons.Outlined.Folder, contentDescription = null, tint = tint, modifier = Modifier.size(16.dp))
    } else {
        Box(Modifier.size(18.dp)) {
            Icon(
                imageVector = Icons.Outlined.Folder,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(15.dp).align(Alignment.TopStart),
            )
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.CallSplit,
                contentDescription = null,
                tint = tint,
                modifier = Modifier
                    .size(10.dp)
                    .align(Alignment.BottomEnd)
                    .offset(x = 2.dp, y = 1.dp),
            )
        }
    }
}
