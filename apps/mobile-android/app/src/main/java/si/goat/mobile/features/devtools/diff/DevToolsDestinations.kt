package si.goat.mobile.features.devtools.diff

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.devtools.files.FilesBrowserScreen
import si.goat.mobile.features.devtools.files.ProjectFilesScreen
import si.goat.mobile.features.devtools.terminal.TerminalScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.sheet

internal data class ResolvedThreadReviewArgs(
    val environmentId: String,
    val scopedThreadId: String,
)

internal data class ResolvedThreadTerminalArgs(
    val environmentId: String,
    val scopedThreadId: String,
    val terminalTarget: GoatTerminalTarget,
)

internal data class ResolvedThreadFilesArgs(
    val environmentId: String,
    val scopedThreadId: String?,
    val projectId: String?,
    val cwd: String?,
    val machineId: String?,
    val projectSubtitle: String?,
    val scopeKey: String?,
)

internal data class ResolvedThreadFileArgs(
    val environmentId: String,
    val scopedThreadId: String?,
    val projectId: String?,
    val cwd: String?,
    val machineId: String?,
    val initialFilePath: String,
    val initialLine: Int?,
    val projectSubtitle: String?,
    val scopeKey: String,
)

internal data class ResolvedProjectFilesArgs(
    val environmentId: String,
    val projectId: String,
    val cwd: String?,
    val projectName: String?,
)

internal fun resolveThreadReviewArgs(
    route: GoatRoute.ThreadReview,
    coreClient: GoatCoreClient,
): ResolvedThreadReviewArgs = ResolvedThreadReviewArgs(
    environmentId = route.ref.environmentId,
    scopedThreadId = coreClient.threadKey(route.ref.environmentId, route.ref.threadId),
)

internal fun resolveThreadTerminalArgs(
    route: GoatRoute.ThreadTerminal,
    coreClient: GoatCoreClient,
): ResolvedThreadTerminalArgs = ResolvedThreadTerminalArgs(
    environmentId = route.ref.environmentId,
    scopedThreadId = coreClient.threadKey(route.ref.environmentId, route.ref.threadId),
    terminalTarget = route.terminal,
)

internal fun resolveThreadFilesArgs(
    route: GoatRoute.ThreadFiles,
    coreClient: GoatCoreClient,
): ResolvedThreadFilesArgs {
    val scope = route.scope
    val scopedThreadId = scope.threadId?.takeIf { it.isNotBlank() }?.let { tid ->
        coreClient.threadKey(scope.environmentId, tid)
    }
    return ResolvedThreadFilesArgs(
        environmentId = scope.environmentId,
        scopedThreadId = scopedThreadId,
        projectId = scope.projectId?.takeIf { it.isNotBlank() },
        cwd = scope.cwd?.takeIf { it.isNotBlank() },
        machineId = scope.machineId?.takeIf { it.isNotBlank() },
        projectSubtitle = scope.projectName?.takeIf { it.isNotBlank() },
        scopeKey = scopedThreadId
            ?: scope.projectId?.let { "project:${scope.environmentId}:$it:${scope.cwd.orEmpty()}" }
            ?: scope.cwd?.let { "cwd:${scope.environmentId}:$it" }
            ?: scope.environmentId,
    )
}

internal fun resolveThreadFileArgs(
    route: GoatRoute.ThreadFile,
    coreClient: GoatCoreClient,
): ResolvedThreadFileArgs {
    val scope = route.scope
    val scopedThreadId = scope.threadId?.takeIf { it.isNotBlank() }?.let { tid ->
        coreClient.threadKey(scope.environmentId, tid)
    }
    val relativePath = route.path
        .map { it.trim() }
        .filter { it.isNotEmpty() }
        .joinToString("/")
    return ResolvedThreadFileArgs(
        environmentId = scope.environmentId,
        scopedThreadId = scopedThreadId,
        projectId = scope.projectId?.takeIf { it.isNotBlank() },
        cwd = scope.cwd?.takeIf { it.isNotBlank() },
        machineId = scope.machineId?.takeIf { it.isNotBlank() },
        initialFilePath = relativePath,
        initialLine = route.line?.takeIf { it >= 1 },
        projectSubtitle = relativePath.ifBlank { scope.projectName },
        scopeKey = "file:${scope.environmentId}:${scopedThreadId ?: scope.projectId.orEmpty()}:$relativePath:${route.line ?: 0}",
    )
}

internal fun resolveProjectFilesArgs(route: GoatRoute.ProjectFiles): ResolvedProjectFilesArgs =
    ResolvedProjectFilesArgs(
        environmentId = route.environmentId,
        projectId = route.projectId,
        cwd = route.cwd?.takeIf { it.isNotBlank() },
        projectName = route.projectName?.takeIf { it.isNotBlank() },
    )

/**
 * Registers Android Wave 3-C developer surface routes (`ThreadReview`, `ThreadReviewComment`,
 * `ThreadTerminal`, `ThreadFiles`, `ThreadFile`, `ProjectFiles`) against [GoatDestinationRegistry].
 */
fun GoatDestinationRegistry.registerDevToolsDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.ThreadReview) { route ->
        val reviewRoute = route as GoatRoute.ThreadReview
        val navigator = LocalGoatNavigator.current
        val reviewScope = rememberCoroutineScope()
        val args = resolveThreadReviewArgs(reviewRoute, coreClient)
        DiffViewerScreen(
            threadId = args.scopedThreadId,
            environmentId = args.environmentId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            onOpenGitOverview = if (navigator.canOpen(GoatRouteName.GitOverview)) {
                { navigator.push(GoatRoute.GitOverview(reviewRoute.ref)) }
            } else {
                null
            },
            onSubmitReviewComment = { target, commentBody ->
                val resolvedEnv = args.environmentId.ifBlank {
                    coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
                        ?: coreClient.workspace.value.hosts.firstOrNull()?.id.orEmpty()
                }
                val resolvedKey = if (resolvedEnv.isNotEmpty()) {
                    coreClient.threadKey(resolvedEnv, reviewRoute.ref.threadId)
                } else {
                    args.scopedThreadId
                }
                reviewScope.launch {
                    DiffReviewCommentDispatcher.submitInlinePrReviewComment(
                        coreClient = coreClient,
                        environmentId = resolvedEnv,
                        threadId = reviewRoute.ref.threadId,
                        target = target,
                        commentBody = commentBody,
                        emitOutcomeKey = resolvedKey,
                    )
                }
            },
        )
    }

    register(GoatRouteName.ThreadReviewComment) { route ->
        val commentRoute = route as GoatRoute.ThreadReviewComment
        val navigator = LocalGoatNavigator.current
        val context = LocalContext.current
        val scope = rememberCoroutineScope()
        val activeSelection = remember { ReviewCommentSelectionStore.get() }
        var draft by remember { mutableStateOf("") }
        var attachments by remember { mutableStateOf<List<ReviewCommentImageAttachment>>(emptyList()) }
        var attachmentError by remember { mutableStateOf<String?>(null) }
        var submitting by remember { mutableStateOf(false) }
        var errorMessage by remember { mutableStateOf<String?>(null) }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(GoatTheme.colors.sheet)
                .windowInsetsPadding(WindowInsets.statusBars)
                .navigationBarsPadding()
                .imePadding(),
        ) {
            if (errorMessage != null) {
                GoatFeedbackBanner(
                    message = errorMessage.orEmpty(),
                    isDanger = true,
                    onDismiss = { errorMessage = null },
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                )
            }
            ReviewAddCommentSheetBody(
                target = activeSelection?.target,
                filePathFallback = activeSelection?.filePath,
                scopeTitleFallback = activeSelection?.scopeTitle ?: "Review",
                allowGeneralComment = true,
                commentText = draft,
                onCommentTextChange = {
                    draft = it
                    if (errorMessage != null) errorMessage = null
                },
                attachments = attachments,
                attachmentError = attachmentError,
                onPasteImageFromClipboard = {
                    val snapshot = attachments
                    scope.launch {
                        val pasted = withContext(Dispatchers.IO) {
                            val payloads = ReviewCommentPasteLogic.readClipboardImagePayloads(context)
                            ReviewCommentPasteLogic.pasteImages(snapshot, payloads) { name, bytes ->
                                ReviewCommentPasteLogic.persistTempImage(context, name, bytes)
                            }
                        }
                        attachments = pasted.attachments
                        attachmentError = pasted.errorMessage
                    }
                },
                onRemoveAttachment = { id ->
                    attachments = attachments.filterNot { it.id == id }
                    attachmentError = null
                },
                onDismiss = {
                    ReviewCommentSelectionStore.clear()
                    navigator.goBack()
                },
                onSubmit = {
                    val trimmed = draft.trim()
                    val activeAttachments = attachments
                    if (trimmed.isEmpty() && activeAttachments.isEmpty()) {
                        navigator.goBack()
                    } else if (!submitting) {
                        submitting = true
                        errorMessage = null
                        val key = coreClient.threadKey(commentRoute.ref.environmentId, commentRoute.ref.threadId)
                        val bodyText = trimmed.ifEmpty { "Attached ${activeAttachments.size} image(s)." }
                        val formatted = ReviewCommentFormatter.format(
                            scopeId = activeSelection?.scopeId ?: "uncommitted",
                            scopeTitle = activeSelection?.scopeTitle ?: "Review",
                            filePath = activeSelection?.filePath,
                            target = activeSelection?.target,
                            commentBody = bodyText,
                        )
                        scope.launch {
                            try {
                                val res = if (activeAttachments.isEmpty()) {
                                    coreClient.sendMessage(key, formatted)
                                } else {
                                    coreClient.sendMessageWithOptions(
                                        key,
                                        formatted,
                                        ComposerSelection(),
                                        activeAttachments.map { att ->
                                            ComposerAttachment(
                                                id = att.id,
                                                name = att.filename,
                                                kind = AttachmentKind.IMAGE,
                                                sizeLabel = att.sizeLabel,
                                                uriString = att.uriString,
                                                mimeType = att.mimeType,
                                                sizeBytes = att.bytes.size.toLong(),
                                            )
                                        },
                                    )
                                }
                                when (res) {
                                    is CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> {
                                        ReviewCommentSelectionStore.clear()
                                        navigator.goBack()
                                    }
                                    is CoreActionResult.Rejected -> {
                                        errorMessage = res.message.ifBlank { res.reason ?: "Comment was rejected." }
                                    }
                                    is CoreActionResult.Unavailable -> {
                                        errorMessage = res.reason
                                    }
                                }
                            } catch (ex: Exception) {
                                errorMessage = ex.message ?: "Failed to submit review comment."
                            } finally {
                                submitting = false
                            }
                        }
                    }
                },
                showGrabber = false,
                modifier = Modifier.weight(1f),
            )
        }
    }

    register(GoatRouteName.ThreadTerminal) { route ->
        val termRoute = route as GoatRoute.ThreadTerminal
        val navigator = LocalGoatNavigator.current
        val args = resolveThreadTerminalArgs(termRoute, coreClient)
        TerminalScreen(
            threadId = args.scopedThreadId,
            environmentId = args.environmentId,
            terminalTarget = args.terminalTarget,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
        )
    }

    register(GoatRouteName.ThreadFiles) { route ->
        val filesRoute = route as GoatRoute.ThreadFiles
        val navigator = LocalGoatNavigator.current
        val args = resolveThreadFilesArgs(filesRoute, coreClient)
        FilesBrowserScreen(
            threadId = args.scopedThreadId,
            environmentId = args.environmentId,
            projectId = args.projectId,
            cwd = args.cwd,
            machineId = args.machineId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = args.projectSubtitle,
            scopeKey = args.scopeKey,
        )
    }

    register(GoatRouteName.ThreadFile) { route ->
        val fileRoute = route as GoatRoute.ThreadFile
        val navigator = LocalGoatNavigator.current
        val args = resolveThreadFileArgs(fileRoute, coreClient)
        FilesBrowserScreen(
            threadId = args.scopedThreadId,
            environmentId = args.environmentId,
            projectId = args.projectId,
            cwd = args.cwd,
            machineId = args.machineId,
            initialFilePath = args.initialFilePath,
            initialLine = args.initialLine,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = args.projectSubtitle,
            scopeKey = args.scopeKey,
        )
    }

    register(GoatRouteName.ProjectFiles) { route ->
        val projectRoute = route as GoatRoute.ProjectFiles
        val navigator = LocalGoatNavigator.current
        val args = resolveProjectFilesArgs(projectRoute)
        ProjectFilesScreen(
            environmentId = args.environmentId,
            projectId = args.projectId,
            cwd = args.cwd,
            projectName = args.projectName,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
        )
    }
}
