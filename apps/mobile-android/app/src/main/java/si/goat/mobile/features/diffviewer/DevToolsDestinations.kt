package si.goat.mobile.features.diffviewer

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import kotlinx.coroutines.launch
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.filesbrowser.FilesBrowserScreen
import si.goat.mobile.features.filesbrowser.ProjectFilesScreen
import si.goat.mobile.features.terminal.TerminalScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.sheet

/**
 * Registers Android Wave 3-C developer surface routes (`ThreadReview`, `ThreadReviewComment`,
 * `ThreadTerminal`, `ThreadFiles`, `ProjectFiles`) against [GoatDestinationRegistry].
 */
fun GoatDestinationRegistry.registerDevToolsDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.ThreadReview) { route ->
        val reviewRoute = route as GoatRoute.ThreadReview
        val navigator = LocalGoatNavigator.current
        DiffViewerScreen(
            threadId = reviewRoute.ref.threadId,
            environmentId = reviewRoute.ref.environmentId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            onOpenGitOverview = if (navigator.canOpen(GoatRouteName.GitOverview)) {
                { navigator.push(GoatRoute.GitOverview(reviewRoute.ref)) }
            } else {
                null
            },
        )
    }

    register(GoatRouteName.ThreadReviewComment) { route ->
        val commentRoute = route as GoatRoute.ThreadReviewComment
        val navigator = LocalGoatNavigator.current
        val scope = rememberCoroutineScope()
        var draft by remember { mutableStateOf("") }
        var submitting by remember { mutableStateOf(false) }
        ReviewAddCommentSheetBody(
            target = null,
            commentText = draft,
            onCommentTextChange = { draft = it },
            onDismiss = { navigator.goBack() },
            onSubmit = {
                val trimmed = draft.trim()
                if (trimmed.isEmpty()) {
                    navigator.goBack()
                } else if (!submitting) {
                    submitting = true
                    val key = coreClient.threadKey(commentRoute.ref.environmentId, commentRoute.ref.threadId)
                    scope.launch {
                        coreClient.sendMessage(key, trimmed)
                        navigator.goBack()
                    }
                }
            },
            showGrabber = false,
            modifier = Modifier
                .fillMaxSize()
                .background(GoatTheme.colors.sheet)
                .windowInsetsPadding(WindowInsets.statusBars)
                .navigationBarsPadding()
                .imePadding(),
        )
    }

    register(GoatRouteName.ThreadTerminal) { route ->
        val termRoute = route as GoatRoute.ThreadTerminal
        val navigator = LocalGoatNavigator.current
        TerminalScreen(
            threadId = termRoute.ref.threadId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
        )
    }

    register(GoatRouteName.ThreadFiles) { route ->
        val filesRoute = route as GoatRoute.ThreadFiles
        val navigator = LocalGoatNavigator.current
        FilesBrowserScreen(
            threadId = filesRoute.scope.threadId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = filesRoute.scope.projectName,
            scopeKey = filesRoute.scope.threadId
                ?: filesRoute.scope.projectId?.let { "project:${filesRoute.scope.environmentId}:$it" }
                ?: filesRoute.scope.cwd,
        )
    }

    register(GoatRouteName.ThreadFile) { route ->
        val fileRoute = route as GoatRoute.ThreadFile
        val navigator = LocalGoatNavigator.current
        val pathLabel = fileRoute.path.joinToString("/")
        FilesBrowserScreen(
            threadId = fileRoute.scope.threadId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            projectSubtitle = pathLabel.ifBlank { fileRoute.scope.projectName },
            scopeKey = "file:${fileRoute.scope.threadId ?: fileRoute.scope.projectId.orEmpty()}:$pathLabel:${fileRoute.line ?: 0}",
        )
    }

    register(GoatRouteName.ProjectFiles) { route ->
        val projectRoute = route as GoatRoute.ProjectFiles
        val navigator = LocalGoatNavigator.current
        ProjectFilesScreen(
            environmentId = projectRoute.environmentId,
            projectId = projectRoute.projectId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
        )
    }
}
