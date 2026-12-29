package si.goat.mobile.features.threads.newtask

import si.goat.mobile.features.threads.composer.rememberMentionLabels
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import android.net.Uri
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandEffect
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.adaptive.adaptiveComposerInput
import si.goat.mobile.features.adaptive.goatChatColumn
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuButton
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.detail.WorktreePreparingHeader
import si.goat.mobile.features.threads.detail.modelBlockText
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * RN `Thread` with draft params (NewTaskDraftRouteScreen.tsx, NewTaskDraftScreen.tsx): the new-thread draft the
 * dock's New thread pushes. The hero names the project and machine, the workspace row picks Local or a new
 * worktree and the branch, and the floating composer capsule sends the first message, which creates the thread;
 * the draft then becomes that thread in place.
 */
@Composable
fun NewTaskDraftScreen(
    draft: GoatThreadDraft,
    coreClient: GoatCoreClient,
    flow: NewTaskFlow,
    onThreadStarted: ((GoatThreadRef) -> Unit)? = null,
) {
    val tr = appCopy()
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    // RN Thread draft canvas is clean white in Light mode and obsidian screen in Dark mode.
    val draftCanvas = if (colors.isDark) colors.screen else colors.card
    val requestId = draft.requestId
    val store = flow.store
    val controller = flow.controller
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val drafts by store.all.collectAsStateWithLifecycle()
    val state = drafts[requestId] ?: store.get(requestId)
    val project = draft.projectRef()?.let { resolveDraftProject(catalog, it) }
    var alert by remember { mutableStateOf<NewTaskAlert?>(null) }
    val isTop = (navigator.topRoute as? GoatRoute.Thread)?.target == GoatThreadTarget.Draft(draft)

    DisposableEffect(requestId) {
        store.activeRequestId = requestId
        store.hold(requestId)
        flow.holdWhile(requestId) {
            navigator.stack.any { ((it.route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft?.requestId == requestId }
        }
        onDispose {
            store.release(requestId)
            if (store.activeRequestId == requestId) store.activeRequestId = null
        }
    }
    // RN useInitialNewTaskProject: a draft whose project is gone returns to the project chooser, which hands the
    // chosen project to this same draft (draftId), so its text stays.
    LaunchedEffect(project == null, catalog.hasLoadedProjects, isTop) {
        if (project == null && catalog.attached && catalog.hasLoadedProjects && isTop) {
            navigator.replace(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("draftId" to requestId))))
        }
    }
    // Also when the machine returns and sends its providers: an offline one may have listed no models.
    val providersVersion by NewTaskModelLists.version.collectAsStateWithLifecycle()
    RelayedModelRecovery(coreClient, state, project, catalog)
    LaunchedEffect(project?.ref, providersVersion, catalog.connectionOf(catalog.environment(project?.environmentId.orEmpty()))?.phase) {
        val ready = project ?: return@LaunchedEffect
        if (state.project != ready.ref) store.update(requestId) { it.copy(project = ready.ref) }
        controller.ensureLoaded(requestId, ready)
        // RN useRememberThreadProject: a registered project becomes the next New thread's default.
        if (catalog.project(ready.ref) != null) coreClient.rememberNewTaskProject(ready.ref)
    }
    // The project's or the computer's settings may arrive, or change, while the draft is open.
    LaunchedEffect(project?.ref, project?.defaultWorkspaceMode, catalog.environment(project?.environmentId)?.worktreesStartFromRemote) {
        project?.let { controller.applyDefaults(requestId, it) }
    }
    LaunchedEffect(state.pendingNotice) {
        val notice = state.pendingNotice?.takeIf { it.isReady } ?: return@LaunchedEffect
        alert = NewTaskAlert(tr("Prompt from a link"), notice.text)
        controller.consumeNotice(requestId)
    }
    // The send runs in the flow's scope; its outcome opens the thread in place or shows RN's refusal.
    LaunchedEffect(state.startResult) {
        when (val outcome = state.startResult) {
            is NewTaskStartOutcome.Started -> {
                onThreadStarted?.invoke(outcome.thread) ?: navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(outcome.thread)))
                controller.finishStart(requestId)
            }
            is NewTaskStartOutcome.Refused -> {
                alert = NewTaskAlert(outcome.title, outcome.message)
                controller.consumeStartResult(requestId)
            }
            NewTaskStartOutcome.Queued -> {
                // The waiting task is listed with the drafts in Threads.
                controller.consumeStartResult(requestId)
                navigator.goBack()
            }
            NewTaskStartOutcome.Ignored, null -> Unit
        }
    }
    fun moveDraft(target: NewTaskProject) {
        store.resetWorkspace(requestId)
        navigator.replace(GoatRoute.Thread(GoatThreadTarget.Draft(draft.copy(environmentId = target.environmentId, projectId = target.id))))
    }
    // RN cycleEnvironment (NewTaskDraftScreen.tsx:357-379): Ctrl+Shift+H moves the draft to the next machine.
    val cyclable = cyclableEnvironments(catalog)
    if (project != null && isTop && cyclable.size > 1) {
        HardwareKeyboardCommandEffect(HardwareKeyboardCommand.CycleHost) {
            val current = (state.fleetOpen as? FleetOpen.Running)?.environmentId ?: project.environmentId
            val next = nextEnvironment(cyclable, current)
            if (!state.submitting && next != null) {
                if (next.fleet != null) {
                    controller.cancelFleetOpen(requestId)
                    controller.openFleetMachine(requestId, next)
                } else {
                    moveDraft(projectOnEnvironment(catalog, project, next.environmentId))
                }
            }
            true
        }
    }
    LaunchedEffect(state.fleetOpen, isTop) {
        if (!isTop || project == null) return@LaunchedEffect
        when (val open = state.fleetOpen) {
            is FleetOpen.Done -> {
                controller.consumeFleetOpen(requestId)
                when (val switch = fleetSwitch(coreClient.newTaskCatalog.value, project, open.environmentId)) {
                    is FleetSwitch.Switched -> moveDraft(switch.project)
                    FleetSwitch.ChooseProject ->
                        navigator.navigate(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("machine" to open.environmentId))))
                }
            }
            is FleetOpen.Failed -> {
                controller.consumeFleetOpen(requestId)
                alert = NewTaskAlert(open.title, open.message)
            }
            else -> Unit
        }
    }
    val context = LocalContext.current
    val pasteImages: (List<Uri>) -> Unit = { uris ->
        controller.addPastedImages(requestId, read = { pastedImageAttachments(context, uris) }) { images, overflow ->
            alert = when {
                images < uris.size -> NewTaskAlert(tr("Could not paste image"), tr("Images can be PNG, JPEG, GIF, WebP, HEIC, AVIF, BMP, TIFF or SVG, up to 10 MB."))
                overflow > 0 -> NewTaskAlert(tr("Too many attachments"), tr("Remove attachments until there are at most $NEW_TASK_MAX_ATTACHMENTS."))
                else -> alert
            }
        }
    }
    // RN usePreventRemove while the first message is being saved.
    BackHandler(enabled = state.submitting) {}

    val draftCwd = project?.let {
        if (state.workspaceMode == NewTaskWorkspaceMode.WORKTREE) it.workspaceRoot else (state.worktreePath ?: it.workspaceRoot)
    }?.takeIf { it.isNotBlank() }
    val canOpenThreadFiles = navigator.canOpen(GoatRouteName.ThreadFiles)
    val canOpenProjectFiles = navigator.canOpen(GoatRouteName.ProjectFiles)
    val canOpenFiles = project != null && draftCwd != null && (canOpenThreadFiles || canOpenProjectFiles)
    val requiresSavedThread = {
        alert = NewTaskAlert(tr("Available after the first message"), tr("This action needs a saved thread."))
    }

    Column(Modifier.fillMaxSize().background(draftCanvas).navigationBarsPadding().imePadding()) {
        NewTaskScreenHeader(
            title = stringResource(R.string.action_new_thread),
            containerColor = draftCanvas,
            allowSidebarToggle = true,
            onBack = { if (!state.submitting) navigator.goBack() },
            trailing = if (project != null) {
                {
                    NewTaskHeaderActionPill(
                        actions = listOf(
                            NewTaskHeaderPillItem(
                                icon = Icons.Outlined.Terminal,
                                label = stringResource(R.string.terminal_title),
                                enabled = !state.submitting,
                                muted = true,
                                onClick = requiresSavedThread,
                            ),
                            NewTaskHeaderPillItem(
                                icon = Icons.Outlined.Folder,
                                label = stringResource(R.string.library_rn_cba3e832ece50257),
                                enabled = !state.submitting && canOpenFiles,
                                muted = !canOpenFiles,
                                onClick = {
                                    val cwd = draftCwd ?: return@NewTaskHeaderPillItem
                                    if (canOpenThreadFiles) {
                                        navigator.navigate(
                                            GoatRoute.ThreadFiles(
                                                GoatFilesScope(
                                                    environmentId = project.environmentId,
                                                    projectId = project.id,
                                                    cwd = cwd,
                                                    projectName = project.title,
                                                ),
                                            ),
                                        )
                                    } else if (canOpenProjectFiles) {
                                        navigator.navigate(GoatRoute.ProjectFiles(project.environmentId, project.id))
                                    }
                                },
                            ),
                            NewTaskHeaderPillItem(
                                icon = Icons.AutoMirrored.Rounded.CallSplit,
                                label = "Git",
                                enabled = !state.submitting,
                                muted = false,
                                onClick = {
                                    if (state.workspaceMode == NewTaskWorkspaceMode.WORKTREE) {
                                        alert = NewTaskAlert(
                                            tr("Available after the first message"),
                                            tr("Start the worktree thread before changing Git."),
                                        )
                                    } else {
                                        requiresSavedThread()
                                    }
                                },
                            ),
                        ),
                    )
                }
            } else {
                null
            },
        )
        ParkedShareNotice(requestId, flow, enabled = project != null && !state.submitting)
        if (project == null) {
            // RN keeps the surface empty until the draft's project is known.
            Spacer(Modifier.weight(1f))
            return@Column
        }
        val environment = catalog.environment(project.environmentId)
        val environmentLabel = environment?.label ?: stringResource(R.string.palette_hint_environment)
        // A fleet machine uses its relaying host's connection, and reads as offline while it cannot be picked.
        val connected = catalog.connectionOf(environment)?.phase == NewTaskConnectionPhase.CONNECTED &&
            environment?.fleet?.status?.selectable != false
        val chooseProject = { if (!state.submitting) navigator.navigate(GoatRoute.NewTaskProject()) }
        val environmentControl: @Composable () -> Unit = {
            NewTaskInlineControl(
                label = stringResource(R.string.b29_new_task_on_machine, environmentLabel),
                accessibilityLabel = tr(
                    draftEnvironmentAccessibilityLabel(
                        environmentLabel,
                        if (connected) NewTaskConnectionPhase.CONNECTED else NewTaskConnectionPhase.OFFLINE,
                    ),
                ),
                icon = Icons.Outlined.Dns,
                enabled = !state.submitting && navigator.canOpen(GoatRouteName.NewTaskEnvironment),
                onClick = { navigator.navigate(GoatRoute.NewTaskEnvironment) },
                trailing = if (connected) null else ({ NewTaskStatusDot(connected = false) }),
            )
        }
        val modelsForProject = state.modelsFor == project.ref
        val effectiveSelection = state.resolveSendSelection(project.ref, deferred = isNewTaskDeliveryDeferred(environment?.fleet != null, connected))
        val modelsSettled = modelsForProject && (state.models is NewTaskLoad.Loaded || state.models is NewTaskLoad.Failed)
        val uploadEnvironmentId = environment?.fleet?.transportEnvironmentId ?: project.environmentId
        if (effectiveSelection == null && modelsSettled && state.missingSelection(project.ref) == null) {
            NoModelDraft(
                requestId = requestId,
                uploadEnvironmentId = uploadEnvironmentId,
                coreClient = coreClient,
                text = state.text,
                attachments = state.attachments,
                submitting = state.submitting,
                message = tr(newTaskModelUnavailableMessage(connected, environmentLabel)),
                environmentControl = environmentControl,
                onTextChange = { if (!state.submitting) controller.setText(requestId, it) },
                onAttachmentsAdded = { controller.addAttachments(requestId, it) },
                onRemoveAttachment = { if (!state.submitting) controller.removeAttachment(requestId, it) },
                onOpenAttachment = { navigator.navigate(newTaskAttachmentRoute(it)) },
                onPasteImageUris = pasteImages,
            )
            return@Column
        }
        // RN draftContextPlacement: below 380dp the hero gives way to a compact row above the composer.
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            if (!draftContextIsCompact(maxHeight.value)) {
                Column(Modifier.fillMaxSize().padding(vertical = 24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Spacer(Modifier.weight(1f))
                    DraftHero(project, !state.submitting, chooseProject, environmentControl)
                    Spacer(Modifier.weight(2f))
                }
            } else {
                Row(
                    Modifier.align(Alignment.BottomStart).fillMaxWidth().padding(horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val label = if (project.isScratch) stringResource(R.string.threads_no_project) else project.title
                    NewTaskInlineControl(
                        label = label,
                        accessibilityLabel = label,
                        icon = Icons.Outlined.Folder,
                        enabled = !state.submitting,
                        onClick = chooseProject,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    environmentControl()
                }
            }
        }
        if (project.isGitRepo && !project.isScratch) {
            WorkspaceControls(state, connected, navigator.canOpen(GoatRouteName.NewTaskBranch), { controller.setWorkspaceMode(requestId, it) }) {
                navigator.navigate(GoatRoute.NewTaskBranch)
            }
        }
        // RN disables Send while a guard blocks the start and says why (review finding 8, pass 6 N7-201).
        val sendGate = newTaskSendGate(state, project, catalog)
        val sendBlockedReason = sendGate.reason ?: sendGate.blockedModel?.let { modelBlockText(it) ?: stringResource(R.string.b25a1_model_unavailable, it.provider) }
            ?: sendGate.missingModel?.let { stringResource(R.string.b25a1_model_not_offered, it.modelLabel.ifBlank { it.modelId }) }
        sendBlockedReason?.let { reason ->
            val canOpenModelSettings = (sendGate.blockedModel != null || sendGate.missingModel != null) &&
                !state.submitting &&
                navigator.canOpen(GoatRouteName.NewTaskThreadSettings)
            Text(
                text = tr.message(reason),
                style = MaterialTheme.typography.bodySmall,
                color = if (canOpenModelSettings) colors.focus else colors.foregroundMuted,
                modifier = Modifier
                    .then(
                        if (canOpenModelSettings) {
                            Modifier.clickable(role = Role.Button) { navigator.navigate(GoatRoute.NewTaskThreadSettings) }
                        } else {
                            Modifier
                        },
                    )
                    .padding(horizontal = 20.dp, vertical = 4.dp),
            )
        }
        val warning = state.deliveryError ?: MAYBE_STARTED.takeIf { state.sent != null && state.queued == null && !state.submitting }
        warning?.let { reason ->
            Text(tr.message(reason), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 20.dp, vertical = 2.dp))
        }
        val canSend = (state.text.isNotBlank() || state.attachments.isNotEmpty()) &&
            !state.submitting &&
            sendGate.allowed &&
            sendGate.reason == null
        if (state.submitting && state.workspaceMode == NewTaskWorkspaceMode.WORKTREE) {
            WorktreePreparingHeader()
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            ) {
                GoatSecondaryButton(
                    text = tr("Cancel setup"),
                    destructive = true,
                    onClick = { controller.cancelWorktreeSetup(requestId) },
                )
                GoatSecondaryButton(
                    text = tr("Work locally"),
                    onClick = {
                        controller.cancelWorktreeSetup(requestId)
                        controller.setWorkspaceMode(requestId, NewTaskWorkspaceMode.LOCAL)
                    },
                )
            }
        }
        val activeSelection = effectiveSelection ?: sendGate.missingModel ?: ComposerSelection()
        val availableModels = if (modelsForProject) state.availableModels else emptyList()
        val isFleetTarget = environment?.fleet != null
        NewTaskDraftComposerBar(
            requestId = requestId,
            environmentId = project.environmentId,
            coreClient = coreClient,
            text = state.text,
            attachments = state.attachments,
            submitting = state.submitting,
            connected = connected,
            canSend = canSend,
            sendBlockedReason = sendBlockedReason,
            selection = activeSelection,
            model = si.goat.mobile.features.threads.ComposerModelOption.resolve(
                models = availableModels,
                modelId = activeSelection.modelId,
                providerInstanceId = activeSelection.providerInstanceId,
            ),
            hasModels = availableModels.isNotEmpty(),
            onTextChange = { if (!state.submitting) controller.setText(requestId, it) },
            onAttachmentsAdded = { controller.addAttachments(requestId, it) },
            onRemoveAttachment = { if (!state.submitting) controller.removeAttachment(requestId, it) },
            onOpenAttachment = { navigator.navigate(newTaskAttachmentRoute(it)) },
            onOpenModelPicker = { if (!state.submitting) navigator.navigate(GoatRoute.NewTaskThreadSettings) },
            onSend = { controller.send(requestId, project) },
            isFleetTarget = isFleetTarget,
            uploadEnvironmentId = uploadEnvironmentId,
            draftCwd = draftCwd,
            onStageContextRecord = { record -> controller.addContextRecord(requestId, record) },
            onSetInteractionMode = { mode -> controller.setInteractionMode(requestId, mode) },
            onPasteImageUris = pasteImages,
        )
    }

    alert?.let { NewTaskAlertDialog(it) { alert = null } }
}

private const val NAME_MARK = "\u0000"

/** RN hero (NewTaskDraftScreen.tsx:1052-1110): "What should we build in {project}?" or, with no project, "What should we work on?". */
@Composable
private fun DraftHero(project: NewTaskProject, enabled: Boolean, onChooseProject: () -> Unit, environmentControl: @Composable () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val heroStyle = MaterialTheme.typography.headlineSmall.copy(
        fontSize = 24.sp,
        lineHeight = 32.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.3).sp,
    )
    val underlineColor = if (enabled) colors.foregroundMuted else colors.foregroundTertiary
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(if (project.isScratch) 8.dp else 20.dp),
    ) {
        if (project.isScratch) {
            Text(tr("What should we work on?"), style = heroStyle, color = colors.foreground, textAlign = TextAlign.Center)
            Row(verticalAlignment = Alignment.CenterVertically) {
                val noProjectLabel = stringResource(R.string.threads_no_project)
                NewTaskInlineControl(label = noProjectLabel, accessibilityLabel = noProjectLabel, icon = Icons.Outlined.Folder, enabled = enabled, onClick = onChooseProject)
                environmentControl()
            }
        } else {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(tr("What should we build"), style = heroStyle, color = colors.foreground, textAlign = TextAlign.Center)
                // The words around the project's name differ by language: "in goat?", "goat에서?".
                val (before, after) = stringResource(R.string.b29_new_task_in_project, NAME_MARK).split(NAME_MARK)
                Row {
                    Text(before, style = heroStyle, color = colors.foreground, modifier = Modifier.alignByBaseline())
                    Text(
                        text = project.title,
                        style = heroStyle,
                        color = if (enabled) colors.foreground else colors.foregroundTertiary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .alignByBaseline()
                            .widthIn(max = 250.dp)
                            .semantics { contentDescription = project.title }
                            .clickable(enabled = enabled, role = Role.Button, onClickLabel = tr("Opens the project picker"), onClick = onChooseProject)
                            .drawBehind {
                                val strokePx = 1.dp.toPx()
                                val y = size.height + 1.dp.toPx()
                                drawLine(
                                    color = underlineColor,
                                    start = Offset(0f, y),
                                    end = Offset(size.width, y),
                                    strokeWidth = strokePx,
                                )
                            },
                    )
                    Text(after, style = heroStyle, color = colors.foreground, modifier = Modifier.alignByBaseline())
                }
            }
            environmentControl()
        }
    }
}

/** RN workspaceControls (NewTaskDraftScreen.tsx:1146-1186): Local or New worktree, then the branch. */
@Composable
private fun WorkspaceControls(
    state: NewTaskDraftState,
    connected: Boolean,
    canOpenBranches: Boolean,
    onWorkspaceMode: (NewTaskWorkspaceMode) -> Unit,
    onChooseBranch: () -> Unit,
) {
    val tr = appCopy()
    val workspaceLabel = newTaskWorkspaceLabel(state.workspaceMode, state.worktreePath)
    val loading = connected && state.branches is NewTaskLoad.Loading && state.availableBranches.isEmpty()
    val branch = state.effectiveBranch
    val branchLabel = when {
        loading -> stringResource(R.string.a8_git_loading_branches)
        branch == null -> tr("Choose branch")
        else -> newTaskBranchLabel(branch, state.startFromOrigin, state.workspaceMode, state.pullRequestReference)
    }
    Row(
        modifier = Modifier.goatChatColumn().padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        NewTaskInlineControl(
            label = tr.phrase(workspaceLabel),
            accessibilityLabel = tr.phrase(workspaceLabel),
            leading = { tint -> NewTaskWorkspaceIcon(state.workspaceMode, state.worktreePath, tint) },
            showChevron = false,
            enabled = !state.submitting,
            onClick = {
                onWorkspaceMode(if (state.workspaceMode == NewTaskWorkspaceMode.LOCAL) NewTaskWorkspaceMode.WORKTREE else NewTaskWorkspaceMode.LOCAL)
            },
        )
        NewTaskInlineControl(
            label = tr(branchLabel),
            accessibilityLabel = when {
                loading -> branchLabel
                state.workspaceMode == NewTaskWorkspaceMode.WORKTREE -> tr("Base branch: $branchLabel")
                else -> tr("Branch: $branchLabel")
            },
            icon = Icons.AutoMirrored.Rounded.CallSplit,
            enabled = !state.submitting && canOpenBranches,
            onClick = onChooseBranch,
            modifier = Modifier.weight(1f, fill = false),
        )
    }
}

/** RN's draft without a model (NewTaskDraftScreen.tsx:1188-1220): the machine, why, and the text + staged attachments so far. */
@Composable
private fun NoModelDraft(
    requestId: String,
    uploadEnvironmentId: String,
    coreClient: GoatCoreClient,
    text: String,
    attachments: List<ComposerAttachment>,
    submitting: Boolean,
    message: String,
    environmentControl: @Composable () -> Unit,
    onTextChange: (String) -> Unit,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int,
    onRemoveAttachment: (String) -> Unit,
    onOpenAttachment: (ComposerAttachment) -> Unit,
    onPasteImageUris: (List<Uri>) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val draftAttachHostCalls = remember(coreClient) {
        object : ComposerAttachHostCalls by coreClient {
            override suspend fun getThreadPersistenceState(threadId: String): CoreValueResult<ThreadPersistenceState> =
                CoreValueResult.Success(ThreadPersistenceState(supported = false, enabled = false, disabled = true))
        }
    }
    Column(
        modifier = Modifier.fillMaxSize(),
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Bottom),
    ) {
        Column(
            modifier = Modifier.goatChatColumn().padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box { environmentControl() }
            Text(tr.message(message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        }
        Box(
            modifier = Modifier
                .goatChatColumn()
                .padding(horizontal = GoatLayout.ComposerScreenInset)
                .padding(top = 4.dp, bottom = 10.dp),
        ) {
            GoatComposerCapsule(
                modifier = Modifier.fillMaxWidth(),
                expanded = attachments.isNotEmpty() || text.contains('\n'),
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
                        visualTransformation = rememberMentionLabels(),
                        reviseEdit = ComposerMentionLinks::keepWhole,
                        onValueChange = onTextChange,
                        placeholder = stringResource(R.string.b29_composer_ask_anything),
                        enabled = !submitting,
                        onPasteImageUris = onPasteImageUris.takeIf { !submitting },
                        modifier = Modifier.adaptiveComposerInput(),
                    )
                },
                action = {
                    GoatComposerSendButton(
                        canSend = false,
                        isRunning = false,
                        onSend = {},
                        onStop = {},
                        sendContentDescription = tr("Send message"),
                    )
                },
            )
        }
    }
}

/** The machines Ctrl+Shift+H steps through: every paired machine, since an offline one queues, and fleet machines that can be picked. */
internal fun cyclableEnvironments(catalog: NewTaskCatalog): List<NewTaskEnvironment> =
    catalog.environments.filter { it.fleet?.status?.selectable ?: true }

/** RN nextEnvironmentId (hardwareKeyboardCommands.ts:98-105). */
internal fun nextEnvironment(environments: List<NewTaskEnvironment>, currentId: String): NewTaskEnvironment? =
    if (environments.size < 2) null else environments[(environments.indexOfFirst { it.environmentId == currentId } + 1) % environments.size]
