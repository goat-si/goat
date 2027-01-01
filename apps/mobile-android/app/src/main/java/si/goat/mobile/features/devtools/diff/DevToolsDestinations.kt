package si.goat.mobile.features.devtools.diff

import si.goat.mobile.designsystem.l10n.diffCopy
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.richcontent.markdown.fileRoutePathSegments
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatDiscardDialog
import si.goat.mobile.designsystem.components.rememberDiscardGuard
import si.goat.mobile.features.devtools.files.FilesBrowserScreen
import si.goat.mobile.features.devtools.files.ProjectFilesScreen
import si.goat.mobile.features.devtools.terminal.TerminalScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.sheet
import si.goat.mobile.navigation.GoatBeforeRemove

internal data class ResolvedThreadReviewArgs(
    val environmentId: String,
    val scopedThreadId: String,
    /** The turn whose changes to open, or null for the working tree. */
    val turnRunId: String?,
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
    turnRunId = route.turnRunId,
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
        // A full path starts with an empty segment (fileRoutePathSegments) and stays full: it can name a file outside the workspace.
        .let { if (route.path.firstOrNull()?.let { first -> first.isEmpty() || first.startsWith("/") } == true) "/" + it.trimStart('/') else it }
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

/** Opens a file above the current one, so Back returns to the document that linked to it. */
private fun GoatNavigator.pushFile(scope: GoatFilesScope, path: String, line: Int?) {
    push(GoatRoute.ThreadFile(scope, fileRoutePathSegments(path), line))
}

/**
 * Registers Android Wave 3-C developer surface routes (`ThreadReview`, `ThreadReviewComment`,
 * `ThreadTerminal`, `ThreadFiles`, `ThreadFile`, `ProjectFiles`) against [GoatDestinationRegistry].
 * Review comments are added to [draftStore], the unsent messages the thread composer shows.
 */
fun GoatDestinationRegistry.registerDevToolsDestinations(coreClient: GoatCoreClient, draftStore: ThreadDraftStore? = null) {
    register(GoatRouteName.ThreadReview) { route ->
        val reviewRoute = route as GoatRoute.ThreadReview
        val navigator = LocalGoatNavigator.current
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
            draftStore = draftStore,
            turnRunId = args.turnRunId,
        )
    }

    register(GoatRouteName.ThreadReviewComment) { route ->
        val commentRoute = route as GoatRoute.ThreadReviewComment
        val navigator = LocalGoatNavigator.current
        val context = LocalContext.current
        val activeSelection = remember { ReviewCommentSelectionStore.get() }
        var draft by remember { mutableStateOf("") }
        val images = rememberReviewCommentImages(coreClient, draftStore)
        val leave = {
            ReviewCommentSelectionStore.clear()
            navigator.goBack()
        }
        val tr = diffCopy()
        val hasComment = draft.isNotBlank() || images.attachments.isNotEmpty()
        val discard = rememberDiscardGuard(isDirty = hasComment, onClose = { leave() })
        BackHandler(enabled = hasComment, onBack = discard::close)
        GoatBeforeRemove { discard.holds() }
        GoatDiscardDialog(discard)
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(GoatTheme.colors.sheet)
                .windowInsetsPadding(WindowInsets.statusBars)
                .navigationBarsPadding()
                .imePadding(),
        ) {
            ReviewAddCommentSheetBody(
                target = activeSelection?.target,
                filePathFallback = activeSelection?.filePath,
                scopeTitleFallback = activeSelection?.scopeTitle ?: "Review",
                allowGeneralComment = true,
                commentText = draft,
                onCommentTextChange = { draft = it },
                attachments = images.attachments,
                attachmentError = images.errorMessage,
                isAddingImage = images.isAdding,
                onPasteImageFromClipboard = images::paste,
                onAddImage = images::pick,
                onRemoveAttachment = images::remove,
                onDismiss = discard::close,
                onSubmit = {
                    val trimmed = draft.trim()
                    if (draftStore == null) {
                        Toast.makeText(context, tr("Open this review from a thread to add a comment."), Toast.LENGTH_LONG).show()
                        return@ReviewAddCommentSheetBody
                    }
                    if (trimmed.isNotEmpty() || images.attachments.isNotEmpty()) {
                        val formatted = ReviewCommentFormatter.format(
                            scopeId = activeSelection?.scopeId ?: "uncommitted",
                            scopeTitle = activeSelection?.scopeTitle ?: "Review",
                            filePath = activeSelection?.filePath,
                            target = activeSelection?.target,
                            commentBody = trimmed.ifEmpty { "Attached ${images.attachments.size} image(s)." },
                        )
                        val key = coreClient.threadKey(commentRoute.ref.environmentId, commentRoute.ref.threadId)
                        val appended = DiffReviewCommentDispatcher.appendToDraft(draftStore, key, formatted, images.attachments)
                        if (appended.rejectedImages > 0) Toast.makeText(context, tr(appended.notice), Toast.LENGTH_LONG).show()
                    }
                    leave()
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
            onOpenMarkdownFileLink = { path, line -> navigator.pushFile(filesRoute.scope, path, line) },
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
            onOpenMarkdownFileLink = { path, line -> navigator.pushFile(fileRoute.scope, path, line) },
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
            onOpenMarkdownFileLink = { path, line ->
                navigator.pushFile(GoatFilesScope(args.environmentId, null, args.projectId, args.cwd, args.projectName), path, line)
            },
        )
    }
}
