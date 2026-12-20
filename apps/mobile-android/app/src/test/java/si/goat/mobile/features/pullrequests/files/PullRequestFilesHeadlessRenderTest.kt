package si.goat.mobile.features.pullrequests.files

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.test.resetMain
import org.junit.Assume
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestDiffResult
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.ThreadPullRequestLink
import si.goat.mobile.features.prs.thread.ThreadPullRequestsSheetContent
import si.goat.mobile.features.prs.thread.ThreadPullRequestsStateHolder
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.files.PullRequestDiffRow
import si.goat.mobile.features.prs.files.PullRequestFileDiffContent
import si.goat.mobile.features.prs.files.PullRequestFileDiffStateHolder
import si.goat.mobile.features.prs.files.PullRequestFileFilterPreferences
import si.goat.mobile.features.prs.files.PullRequestFilesSheetContent
import si.goat.mobile.features.prs.files.PullRequestFilesStateHolder

/**
 * Headless Light/Dark renders for slice `files` (`PullRequestFiles`, `PullRequestFile`, `ThreadPullRequests`).
 * Skipped unless environment variable `A7_RENDER_DIR` is set.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class PullRequestFilesHeadlessRenderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val targetOffline = PullRequestTarget("host-cc03-ts", "proj-goat", "goat-si/goat", 6537)

    private fun idle() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))
    }

    private fun screens(): List<Pair<String, () -> (@Composable () -> Unit)>> = listOf(
        "files-sheet-loaded" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val client = previewClientWithOfflineMachine()
            val holder = PullRequestFilesStateHolder(
                target = target6537,
                commit = null,
                coreClient = client,
                preferences = PullRequestFileFilterPreferences(initialHideTestFiles = false),
                scope = scope,
            )
            holder.load()
            idle()
            holder.toggleViewed("app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt")
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                PullRequestFilesSheetContent(
                    state = state,
                    canOpenFile = { true },
                    onClose = {},
                    onToggleHideTestFiles = {},
                    onShowAllFiles = {},
                    onToggleDirectory = {},
                    onSelectFile = {},
                    onLoadMore = {},
                    onRetry = {},
                )
            }
            content
        },
        "files-sheet-only-tests" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val base = previewClientWithOfflineMachine()
            val onlyTestsClient = object : GoatCoreClient by base {
                override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> =
                    CoreValueResult.Success(
                        PullRequestDiffResult(
                            patch = "diff --git a/app/src/test/java/FooTest.kt b/app/src/test/java/FooTest.kt\n" +
                                "--- /dev/null\n+++ b/app/src/test/java/FooTest.kt\n@@ -0,0 +1,2 @@\n+class FooTest\n+val x = 1\n",
                            truncated = false,
                            nextCursor = null,
                        ),
                    )
            }
            val holder = PullRequestFilesStateHolder(
                target = target6537,
                commit = null,
                coreClient = onlyTestsClient,
                preferences = PullRequestFileFilterPreferences(initialHideTestFiles = true),
                scope = scope,
            )
            holder.load()
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                PullRequestFilesSheetContent(
                    state = state,
                    canOpenFile = { true },
                    onClose = {},
                    onToggleHideTestFiles = {},
                    onShowAllFiles = {},
                    onToggleDirectory = {},
                    onSelectFile = {},
                    onLoadMore = {},
                    onRetry = {},
                )
            }
            content
        },
        "file-diff-loaded" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val client = previewClientWithOfflineMachine()
            val drafts = PullRequestReviewDraftStore()
            drafts.update(target6537) { draft ->
                draft.copy(
                    comments = listOf(
                        PendingReviewComment(
                            id = "draft-1",
                            path = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
                            position = PullRequestReviewPosition.Added(11),
                            body = "Also short-circuit when new is empty.",
                            headSha = "a66bf5f200006537",
                            code = "        if (old == new || old.isEmpty()) return emptyList()",
                        ),
                    ),
                )
            }
            val holder = PullRequestFileDiffStateHolder(
                target = target6537,
                initialPath = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
                commit = null,
                coreClient = client,
                drafts = drafts,
                preferences = PullRequestFileFilterPreferences(initialHideTestFiles = false),
                scope = scope,
            )
            holder.load()
            idle()
            val firstAdded = holder.uiState.value.rows.filterIsInstance<PullRequestDiffRow.Line>()
                .firstOrNull { it.line.newLineNumber == 12 }
            if (firstAdded != null) holder.selectRow(firstAdded.id)
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                PullRequestFileDiffContent(
                    state = state,
                    canDrawReview = true,
                    canDrawComment = true,
                    canDrawInlineComment = true,
                    canDrawFiles = true,
                    onBack = {},
                    onToggleWordWrap = {},
                    onToggleHideTestFiles = {},
                    onShowAllFiles = {},
                    onSubmitReview = {},
                    onAddComment = {},
                    onCommentSelectedLine = {},
                    onCopySelectedLine = {},
                    onReloadChanges = {},
                    onPullRefresh = {},
                    onRetryRemaining = {},
                    onVisibleFileChange = {},
                    onTapLine = {},
                    onLongPressLine = {},
                    onToggleFileCollapsed = {},
                    onToggleFileViewed = {},
                    onPressNotice = {},
                    onPressCommentRow = {},
                    onOpenFilesSheet = {},
                )
            }
            content
        },
        "file-diff-stale" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val base = previewClientWithOfflineMachine()
            var sha = "sha-old-1"
            val client = object : GoatCoreClient by base {
                override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                    val res = base.loadPullRequestDetail(ref) as CoreValueResult.Success
                    return CoreValueResult.Success(res.value.copy(headSha = sha))
                }
            }
            val holder = PullRequestFileDiffStateHolder(
                target = target6537,
                initialPath = "app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
                commit = null,
                coreClient = client,
                drafts = PullRequestReviewDraftStore(),
                preferences = PullRequestFileFilterPreferences(),
                scope = scope,
            )
            holder.load()
            idle()
            sha = "sha-new-2"
            holder.refreshDetail()
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                PullRequestFileDiffContent(
                    state = state,
                    canDrawReview = true,
                    canDrawComment = true,
                    canDrawInlineComment = true,
                    canDrawFiles = true,
                    onBack = {},
                    onToggleWordWrap = {},
                    onToggleHideTestFiles = {},
                    onShowAllFiles = {},
                    onSubmitReview = {},
                    onAddComment = {},
                    onCommentSelectedLine = {},
                    onCopySelectedLine = {},
                    onReloadChanges = {},
                    onPullRefresh = {},
                    onRetryRemaining = {},
                    onVisibleFileChange = {},
                    onTapLine = {},
                    onLongPressLine = {},
                    onToggleFileCollapsed = {},
                    onToggleFileViewed = {},
                    onPressNotice = {},
                    onPressCommentRow = {},
                    onOpenFilesSheet = {},
                )
            }
            content
        },
        "file-diff-unavailable" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val base = previewClientWithOfflineMachine()
            val emptyDiffClient = object : GoatCoreClient by base {
                override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> =
                    CoreValueResult.Success(PullRequestDiffResult(patch = "", truncated = false, nextCursor = null))
            }
            val holder = PullRequestFileDiffStateHolder(
                target = target6537,
                initialPath = "",
                commit = null,
                coreClient = emptyDiffClient,
                drafts = PullRequestReviewDraftStore(),
                preferences = PullRequestFileFilterPreferences(),
                scope = scope,
            )
            holder.load()
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                PullRequestFileDiffContent(
                    state = state,
                    canDrawReview = true,
                    canDrawComment = true,
                    canDrawInlineComment = true,
                    canDrawFiles = true,
                    onBack = {},
                    onToggleWordWrap = {},
                    onToggleHideTestFiles = {},
                    onShowAllFiles = {},
                    onSubmitReview = {},
                    onAddComment = {},
                    onCommentSelectedLine = {},
                    onCopySelectedLine = {},
                    onReloadChanges = {},
                    onPullRefresh = {},
                    onRetryRemaining = {},
                    onVisibleFileChange = {},
                    onTapLine = {},
                    onLongPressLine = {},
                    onToggleFileCollapsed = {},
                    onToggleFileViewed = {},
                    onPressNotice = {},
                    onPressCommentRow = {},
                    onOpenFilesSheet = {},
                )
            }
            content
        },
        "thread-prs-loaded" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val client = previewClientWithOfflineMachine()
            val holder = ThreadPullRequestsStateHolder(GoatThreadRef("host-mac-lan", "thread-1"), client, scope)
            holder.load()
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                ThreadPullRequestsSheetContent(
                    state = state,
                    menuActionsFor = holder::menuActionsFor,
                    canOpenPullRequest = { true },
                    onClose = {},
                    onRetry = {},
                    onOpenPullRequest = {},
                    onLinkSubmit = {},
                    onMenuAction = { _, _ -> },
                    onDismissAlert = {},
                )
            }
            content
        },
        "thread-prs-empty" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val base = previewClientWithOfflineMachine()
            val emptyClient = object : GoatCoreClient by base {
                override suspend fun loadThreadPullRequests(
                    environmentId: String,
                    threadId: String,
                ): CoreValueResult<List<ThreadPullRequestLink>> = CoreValueResult.Success(emptyList())
            }
            val holder = ThreadPullRequestsStateHolder(GoatThreadRef("host-mac-lan", "thread-empty"), emptyClient, scope)
            holder.load()
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                ThreadPullRequestsSheetContent(
                    state = state,
                    menuActionsFor = holder::menuActionsFor,
                    canOpenPullRequest = { true },
                    onClose = {},
                    onRetry = {},
                    onOpenPullRequest = {},
                    onLinkSubmit = {},
                    onMenuAction = { _, _ -> },
                    onDismissAlert = {},
                )
            }
            content
        },
        "thread-prs-offline" to {
            val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
            val client = previewClientWithOfflineMachine()
            val holder = ThreadPullRequestsStateHolder(GoatThreadRef(targetOffline.environmentId, "thread-1"), client, scope)
            holder.load()
            idle()
            val content: @Composable () -> Unit = {
                val state by holder.uiState.collectAsState()
                ThreadPullRequestsSheetContent(
                    state = state,
                    menuActionsFor = holder::menuActionsFor,
                    canOpenPullRequest = { true },
                    onClose = {},
                    onRetry = {},
                    onOpenPullRequest = {},
                    onLinkSubmit = {},
                    onMenuAction = { _, _ -> },
                    onDismissAlert = {},
                )
            }
            content
        },
    )

    @Test
    fun rendersEveryFilesSliceScreenInLightAndDark() {
        val outDir = System.getenv("A7_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        Assume.assumeTrue("set A7_RENDER_DIR to write headless renders", outDir != null)
        outDir!!.mkdirs()
        Dispatchers.resetMain()
        screens().forEach { (name, factory) ->
            listOf(false to "light", true to "dark").forEach { (dark, suffix) ->
                val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
                val activity = controller.get()
                val content = factory()
                activity.setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) { content() }
                    }
                }
                idle()
                val bitmap = captureAllWindows(activity)
                File(outDir, "a7-files-$name-$suffix.png").outputStream().use {
                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
                }
                controller.pause().stop().destroy()
                idle()
            }
        }
    }

    private fun captureAllWindows(activity: Activity): Bitmap {
        val decor = activity.window.decorView
        val width = decor.width
        val height = decor.height
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        rootViews().filter { it.isAttachedToWindow && it.width > 0 && it.height > 0 }.forEach { view ->
            val params = view.layoutParams as? WindowManager.LayoutParams
            if (view !== decor && params != null && (params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND) != 0) {
                canvas.drawColor(android.graphics.Color.argb((params.dimAmount * 255).toInt(), 0, 0, 0))
            }
            val dx = if (view.width < width) (width - view.width) / 2f else 0f
            val dy = if (view.height < height) (height - view.height) / 2f else 0f
            canvas.save()
            canvas.translate(dx, dy)
            view.draw(canvas)
            canvas.restore()
        }
        return bitmap
    }

    @Suppress("UNCHECKED_CAST")
    private fun rootViews(): List<View> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.toList()
    }
}
