package si.goat.mobile.features.pullrequests.activity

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
import androidx.compose.runtime.CompositionLocalProvider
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
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReviewGuideResult
import si.goat.mobile.features.prs.data.PullRequestReviewGuideRun
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.activity.ActivityFilterKind
import si.goat.mobile.features.prs.activity.DEFAULT_ACTIVITY_FILTER
import si.goat.mobile.features.prs.activity.GuideDiffRow
import si.goat.mobile.features.prs.activity.PullRequestActivityTabContent
import si.goat.mobile.features.prs.activity.PullRequestActivityUiState
import si.goat.mobile.features.prs.activity.PullRequestDiscussionScreenContent
import si.goat.mobile.features.prs.activity.PullRequestDiscussionUiState
import si.goat.mobile.features.prs.activity.PullRequestGuideStopContent
import si.goat.mobile.features.prs.activity.PullRequestGuideStopDiffState
import si.goat.mobile.features.prs.activity.PullRequestGuideTabContent
import si.goat.mobile.features.prs.activity.PullRequestGuideUiState
import si.goat.mobile.features.prs.activity.TimelineRowItem
import si.goat.mobile.features.prs.activity.buildTimelineRows
import si.goat.mobile.features.prs.activity.parseUnifiedPatchFiles

/**
 * Headless Light/Dark Robolectric renders for every screen and state in the A7 activity slice.
 * Skipped unless env A7_RENDER_DIR is set.
 * Writes PNGs named a7-activity-<screen>-<state>-<light|dark>.png.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class PullRequestActivityHeadlessRenderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val target6550 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6550)

    private fun idle(animated: Boolean = false) {
        val looper = shadowOf(Looper.getMainLooper())
        if (animated) {
            // Indeterminate CircularProgressIndicator schedules endless Choreographer frames under Robolectric.
            repeat(64) { looper.runOneTask() }
        } else {
            looper.idleFor(Duration.ofSeconds(1))
        }
    }

    private fun testNavigator(): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequestDiscussion) { }
            register(GoatRouteName.PullRequestGuideStop) { }
            register(GoatRouteName.PullRequestFile) { }
            register(GoatRouteName.PullRequestEdit) { }
            register(GoatRouteName.PullRequestReview) { }
        }
        return GoatNavigator(GoatNavigationState(), registry)
    }

    private data class Fixtures(
        val office: PullRequestEnvironment,
        val detail6537: PullRequestDetail,
        val activity6537: PullRequestActivity,
        val guide6537: PullRequestReviewGuideResult,
        val diffFiles6537: Map<String, List<GuideDiffRow>>,
    )

    private fun loadFixtures(): Fixtures = runBlocking {
        val preview = previewClientWithOfflineMachine()
        val envs = (preview.loadPullRequestEnvironments() as CoreValueResult.Success).value
        val office = envs.first { it.id == "host-mac-lan" }
        val detail = (preview.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        val activity = (preview.loadPullRequestActivity(target6537.ref) as CoreValueResult.Success).value
        val guide = (preview.loadPullRequestReviewGuide(target6537.ref) as CoreValueResult.Success).value
        val diff = (preview.loadPullRequestDiff(PullRequestDiffInput(target6537.ref)) as CoreValueResult.Success).value
        Fixtures(
            office = office,
            detail6537 = detail,
            activity6537 = activity,
            guide6537 = guide,
            diffFiles6537 = parseUnifiedPatchFiles(diff.patch),
        )
    }

    private fun screens(fx: Fixtures): List<Pair<String, @Composable () -> Unit>> {
        val permissions = PullRequestPermissions.of(fx.office, fx.detail6537)
        val terminology = ChangeRequestTerminology.forProvider(fx.detail6537.provider)
        val populatedRows = buildTimelineRows(fx.activity6537, DEFAULT_ACTIVITY_FILTER)
        val thread = fx.activity6537.reviewThreads.first()
        val guide = fx.guide6537.guide!!

        return listOf(
            "activity-tab-populated" to {
                PullRequestActivityTabContent(
                    target = target6537,
                    state = PullRequestActivityUiState(
                        pending = false,
                        activity = fx.activity6537,
                        filter = DEFAULT_ACTIVITY_FILTER,
                        rows = populatedRows,
                        hiddenCount = 0,
                    ),
                    permissions = permissions,
                    terminology = terminology,
                    onFilterChange = {},
                    displayedReactions = { _, list -> list },
                    onToggleReaction = { _, _, _ -> },
                    onDismissReactionError = {},
                )
            },
            "activity-tab-empty" to {
                PullRequestActivityTabContent(
                    target = target6537,
                    state = PullRequestActivityUiState(
                        pending = false,
                        activity = fx.activity6537,
                        filter = DEFAULT_ACTIVITY_FILTER.copy(kind = ActivityFilterKind.COMMITS),
                        rows = listOf(TimelineRowItem.Empty),
                        hiddenCount = 5,
                    ),
                    permissions = permissions,
                    terminology = terminology,
                    onFilterChange = {},
                    displayedReactions = { _, list -> list },
                    onToggleReaction = { _, _, _ -> },
                    onDismissReactionError = {},
                )
            },
            "activity-tab-unavailable" to {
                PullRequestActivityTabContent(
                    target = target6537,
                    state = PullRequestActivityUiState(
                        pending = false,
                        unavailable = "Activity isn't available on this host.",
                    ),
                    permissions = permissions,
                    terminology = terminology,
                    onFilterChange = {},
                    displayedReactions = { _, list -> list },
                    onToggleReaction = { _, _, _ -> },
                    onDismissReactionError = {},
                )
            },
            "discussion-populated" to {
                PullRequestDiscussionScreenContent(
                    target = target6537,
                    state = PullRequestDiscussionUiState(
                        activityLoading = false,
                        detail = fx.detail6537,
                        environment = fx.office,
                        thread = thread,
                        comments = thread.comments,
                        nextCursor = "cursor-page-2",
                        replyBody = "",
                    ),
                    onBack = {},
                    onToggleResolved = {},
                    onLoadMore = {},
                    onReplyBodyChange = {},
                    onPostReply = {},
                    displayedReactions = { _, list -> list },
                    onToggleReaction = { _, _, _ -> },
                    onEditOpening = {},
                    onDismissReactionError = {},
                )
            },
            "guide-tab-outline" to {
                PullRequestGuideTabContent(
                    target = target6537,
                    state = PullRequestGuideUiState(
                        enabled = true,
                        canWrite = true,
                        data = fx.guide6537,
                        isPending = false,
                    ),
                    wordWrap = false,
                    onRefresh = {},
                    onWrite = {},
                    onToggleWordWrap = {},
                )
            },
            "guide-tab-empty" to {
                PullRequestGuideTabContent(
                    target = target6550,
                    state = PullRequestGuideUiState(
                        enabled = true,
                        canWrite = true,
                        data = PullRequestReviewGuideResult(guide = null, run = null, currentHeadSha = "head-1"),
                        isPending = false,
                    ),
                    wordWrap = false,
                    onRefresh = {},
                    onWrite = {},
                    onToggleWordWrap = {},
                )
            },
            "guide-tab-stale" to {
                PullRequestGuideTabContent(
                    target = target6537,
                    state = PullRequestGuideUiState(
                        enabled = true,
                        canWrite = true,
                        data = fx.guide6537.copy(currentHeadSha = "new-head-sha-9999"),
                        isPending = false,
                    ),
                    wordWrap = false,
                    onRefresh = {},
                    onWrite = {},
                    onToggleWordWrap = {},
                )
            },
            "guide-tab-writing" to {
                PullRequestGuideTabContent(
                    target = target6550,
                    state = PullRequestGuideUiState(
                        enabled = true,
                        canWrite = true,
                        data = PullRequestReviewGuideResult(
                            guide = null,
                            run = PullRequestReviewGuideRun.Running("head-1", "2026-12-19T00:40:00Z"),
                            currentHeadSha = "head-1",
                        ),
                        isPending = false,
                    ),
                    wordWrap = false,
                    onRefresh = {},
                    onWrite = {},
                    onToggleWordWrap = {},
                )
            },
            "guide-tab-failed" to {
                PullRequestGuideTabContent(
                    target = target6550,
                    state = PullRequestGuideUiState(
                        enabled = true,
                        canWrite = true,
                        data = PullRequestReviewGuideResult(
                            guide = null,
                            run = PullRequestReviewGuideRun.Failed(
                                "head-1",
                                "2026-12-19T00:42:00Z",
                                "The provider timed out while reading the diff.",
                            ),
                            currentHeadSha = "head-1",
                        ),
                        isPending = false,
                    ),
                    wordWrap = false,
                    onRefresh = {},
                    onWrite = {},
                    onToggleWordWrap = {},
                )
            },
            "guide-stop-excerpt" to {
                PullRequestGuideStopContent(
                    target = target6537,
                    requestedPosition = 0,
                    guideHeadSha = guide.headSha,
                    guideGeneratedAt = guide.generatedAt,
                    guideState = PullRequestGuideUiState(
                        enabled = true,
                        canWrite = true,
                        data = fx.guide6537,
                        isPending = false,
                    ),
                    diffState = PullRequestGuideStopDiffState(
                        detail = fx.detail6537,
                        environment = fx.office,
                        filesByPath = fx.diffFiles6537,
                        loadingDiff = false,
                    ),
                    wordWrap = false,
                    onBack = {},
                    onToggleWordWrap = {},
                    onRefreshGuide = {},
                    onWriteGuide = {},
                    onFinishTour = {},
                )
            },
        )
    }

    @Test
    fun rendersEveryActivitySliceScreenInLightAndDark() {
        val outDir = System.getenv("A7_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        Assume.assumeTrue("set A7_RENDER_DIR to write headless renders", outDir != null)
        outDir!!.mkdirs()
        Dispatchers.resetMain()
        val fx = loadFixtures()
        val navigator = testNavigator()

        screens(fx).forEach { (name, content) ->
            val animated = name == "guide-tab-writing"
            listOf(false to "light", true to "dark").forEach { (dark, suffix) ->
                val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
                val activity = controller.get()
                activity.setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                            Surface(modifier = Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                                content()
                            }
                        }
                    }
                }
                idle(animated = animated)
                val bitmap = captureAllWindows(activity)
                File(outDir, "a7-activity-$name-$suffix.png").outputStream().use {
                    bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
                }
                controller.pause().stop().destroy()
                idle(animated = animated)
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
