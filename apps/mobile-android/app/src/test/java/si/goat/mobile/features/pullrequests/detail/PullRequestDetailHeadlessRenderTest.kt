package si.goat.mobile.features.pullrequests.detail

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
import androidx.compose.ui.Modifier
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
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
import si.goat.mobile.features.prs.data.PullRequestStack
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.detail.PullRequestConfirmations
import si.goat.mobile.features.prs.detail.PullRequestDetailScreen
import si.goat.mobile.features.prs.detail.PullRequestDetailUiState

/**
 * Headless Light/Dark renders for the A7 PR detail slice.
 * Skipped unless `A7_RENDER_DIR` is set; writes `a7-detail-pr-detail-<state>-<light|dark>.png`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class PullRequestDetailHeadlessRenderTest {
    private fun idle() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))
    }

    private fun loadPreviewState(
        target: PullRequestTarget,
        withStack: Boolean = false,
        withCloseConfirm: Boolean = false,
    ): PullRequestDetailUiState = runBlocking {
        val client = previewClientWithOfflineMachine()
        val envs = (client.loadPullRequestEnvironments() as CoreValueResult.Success).value
        val env = envs.firstOrNull { it.id == target.environmentId }
        val detailResult = client.loadPullRequestDetail(target.ref)
        val detail = (detailResult as? CoreValueResult.Success)?.value
        val failure = detailResult as? CoreValueResult.Failure
        val activity = if (detail != null) {
            (client.loadPullRequestActivity(target.ref) as? CoreValueResult.Success)?.value
        } else {
            null
        }
        val threads = if (detail != null) {
            (client.loadPullRequestLinkedThreads(target.ref) as? CoreValueResult.Success)?.value.orEmpty()
        } else {
            emptyList()
        }
        val stack = if (withStack && detail != null) {
            PullRequestStack(
                id = "stack-1",
                number = detail.number,
                url = detail.url,
                base = "main",
                layers = listOf(
                    PullRequestStack.Layer(6536, "android/diff-core", PullRequestState.MERGED, "Unified diff core", headSha = "aaa111"),
                    PullRequestStack.Layer(detail.number, detail.headBranch, detail.state, detail.title, detail.isDraft, detail.headSha),
                ),
            )
        } else {
            null
        }
        PullRequestDetailUiState(
            target = target,
            environment = env,
            detail = detail,
            activity = activity,
            stack = stack,
            stackFresh = stack != null,
            linkedThreads = threads,
            isLoading = false,
            errorMessage = failure?.message,
            isUnavailable = failure?.isUnavailable == true,
            pendingConfirmation = if (withCloseConfirm && detail != null) PullRequestConfirmations.close(detail) else null,
        )
    }

    private fun renderScreen(state: PullRequestDetailUiState): @Composable () -> Unit = {
        PullRequestDetailScreen(
            state = state,
            pendingReviewCommentCount = 0,
            canDrawReview = true,
            canDrawEdit = true,
            canDrawReviewers = true,
            canDrawLabels = true,
            canDrawThread = true,
            canDrawLayer = { true },
            onBack = {},
            onSelectTab = {},
            onRefresh = {},
            onHeaderAction = {},
            onSelectStatusAction = {},
            onCopyBranch = {},
            onOpenLayer = {},
            onOpenReviewers = {},
            onOpenLabels = {},
            onOpenReview = {},
            onSelectAgentEvent = {},
            onApproveWorkflows = {},
            onUpdateBranch = {},
            onSelectMergeMethod = {},
            onPerformImmediateAction = {},
            onConfirmMerge = { _, _ -> },
            onRetryStack = {},
            onTaskToggle = { _, _ -> },
            onToggleReaction = { _, _ -> },
            onOpenUrl = {},
            onConfirmDialog = {},
            onDismissConfirmDialog = {},
            onDismissAlert = {},
            activityTabContent = { _, _, _ -> },
            guideTabContent = { _, _, _ -> },
        )
    }

    private fun states(): List<Pair<String, PullRequestDetailUiState>> {
        val openTarget = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
        val conflictTarget = PullRequestTarget("host-mac-lan", "proj-pen", "goat-si/pen", 812)
        val draftTarget = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6541)
        val mergedTarget = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6520)
        val offlineTarget = PullRequestTarget("host-cc03-ts", "proj-goat", "goat-si/goat", 6537)
        return listOf(
            "overview-open" to loadPreviewState(openTarget),
            "overview-stack" to loadPreviewState(openTarget, withStack = true),
            "overview-conflicting" to loadPreviewState(conflictTarget),
            "overview-draft" to loadPreviewState(draftTarget),
            "overview-merged" to loadPreviewState(mergedTarget),
            "loading" to PullRequestDetailUiState(target = openTarget, isLoading = true),
            "offline-error" to loadPreviewState(offlineTarget),
            "confirm-close" to loadPreviewState(openTarget, withCloseConfirm = true),
        )
    }

    @Test
    fun rendersPullRequestDetailStatesInLightAndDark() {
        val outDir = System.getenv("A7_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        Assume.assumeTrue("set A7_RENDER_DIR to write headless renders", outDir != null)
        outDir!!.mkdirs()
        Dispatchers.resetMain()
        states().forEach { (stateName, uiState) ->
            listOf(false to "light", true to "dark").forEach { (dark, themeSuffix) ->
                val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
                val activity = controller.get()
                val content = renderScreen(uiState)
                activity.setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                            content()
                        }
                    }
                }
                idle()
                val bitmap = captureAllWindows(activity)
                File(outDir, "a7-detail-pr-detail-$stateName-$themeSuffix.png").outputStream().use {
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
