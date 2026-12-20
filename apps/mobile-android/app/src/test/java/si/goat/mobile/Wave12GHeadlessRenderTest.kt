package si.goat.mobile

import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assume
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.threads.agents.BackgroundTask
import si.goat.mobile.features.threads.agents.CapsuleStopPolicy
import si.goat.mobile.features.threads.agents.ComposerTriggerMenu
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.RunStopState
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentFloatingCapsule
import si.goat.mobile.features.threads.agents.SubagentRoster
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.TurnRun
import si.goat.mobile.features.library.projects.CloudAndProjectsViewModel
import si.goat.mobile.features.library.projects.CloudWorkspacesScreen
import si.goat.mobile.features.library.projects.CloudProjectsRepository
import si.goat.mobile.features.library.projects.IncomingShareDraft
import si.goat.mobile.features.library.projects.IncomingShareHandoff
import si.goat.mobile.features.library.projects.PreviewCloudProjectsRepository
import si.goat.mobile.features.library.projects.ProjectsManagerScreen
import si.goat.mobile.features.library.projects.QrApprovalSheet
import si.goat.mobile.features.library.projects.UnavailableApprovalSigner
import si.goat.mobile.features.inbox.DecisionEnvironment
import si.goat.mobile.features.inbox.DecisionHistoryPage
import si.goat.mobile.features.inbox.DecisionHistoryScreen
import si.goat.mobile.features.prs.review.PRInlineReviewScreen
import si.goat.mobile.features.inbox.PreviewReviewDecisionsRepository
import si.goat.mobile.features.prs.review.ReviewAndDecisionsViewModel
import si.goat.mobile.features.prs.review.ReviewDiffParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.app.MainActivity

/**
 * Headless Light/Dark renders of every Wave 12G screen for PR evidence (Native Port Charter section 5).
 * The screens are not mounted in the shell yet (trunk keeper wires them), so this renders them with the
 * preview repositories through Robolectric native graphics. Skipped unless W12G_RENDER_DIR is set.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Wave12GHeadlessRenderTest {

    private val demoPatch = listOf(
        "@@ -12,6 +12,7 @@ fun SubagentFloatingCapsule()",
        "     val colors = GoatTheme.colors",
        "-    val shape = RoundedCornerShape(14.dp)",
        "-    Divider()",
        "+    val shape = RoundedCornerShape(50)",
        "+    // one capsule, flat segments",
        "+    Surface(shape = shape) {",
        "     Row {",
        "         CounterSegment(pill)",
        "         StopSegment(stop)",
    ).joinToString("\n")

    private fun idle() {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(2))
    }

    private fun screens(): List<Pair<String, () -> (@Composable () -> Unit)>> {
        val nowSec = System.currentTimeMillis() / 1000
        val c22 = "A".repeat(22)
        val p43 = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
        val r16 = "C".repeat(16)
        return listOf(
            "agent-capsule" to {
                val working = SubagentRoster.derive(
                    listOf(TurnRun(id = "r1", ordinal = 1, startedAtMs = 1, active = true)),
                    listOf(
                        SubagentEntry("a", "lint", "r1", SubagentStatus.RUNNING, 2, 2),
                        SubagentEntry("b", "tests", "r1", SubagentStatus.COMPLETED, 3, 3),
                    ),
                )
                val tasks = listOf(
                    BackgroundTask(id = "t1", label = "Audit RN parity", kind = "subagent", childThreadId = "c1"),
                    BackgroundTask(id = "t2", label = "Run unit tests", kind = "subagent", childThreadId = "c2"),
                )
                val stuck = RunStopState(runId = "r1", unresponsive = true, forceStopSupported = true, canForceStop = true)
                val content: @Composable () -> Unit = {
                    Column(Modifier.fillMaxSize().statusBarsPadding().padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                        SubagentFloatingCapsule(SubagentRoster.pillSegment(working), CapsuleStopPolicy.statusLabel(null, emptyList(), 0, 12_000), null, {}, {})
                        SubagentFloatingCapsule(null, CapsuleStopPolicy.statusLabel(null, tasks), CapsuleStopPolicy.resolve(null, tasks, false, true), {}, {})
                        SubagentFloatingCapsule(null, CapsuleStopPolicy.statusLabel(stuck, emptyList()), CapsuleStopPolicy.resolve(stuck, emptyList(), false, true), {}, {})
                        ComposerTriggerMenu(listOf(ComposerTriggerMenuLogic.bareAtCategories()), null, {})
                    }
                }
                content
            },
            "composer-slash-menu" to {
                val ctx = SlashCommandContext(atMessageStart = true, offersBoard = true, offersPlanMode = true, offersFork = true, offersClear = true, offersSideChat = true)
                val content: @Composable () -> Unit = {
                    Column(Modifier.fillMaxSize().statusBarsPadding().padding(16.dp)) {
                        ComposerTriggerMenu(ComposerTriggerMenuLogic.slashCommands("", ctx), null, {})
                    }
                }
                content
            },
            "pr-inline-review" to {
                val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
                vm.loadReview("git:branch-range", "Changes", listOf(ReviewDiffParser.parseFilePatch("f1", "SubagentFloatingCapsule.kt", demoPatch)))
                vm.longPressLine("SubagentFloatingCapsule.kt", 1)
                vm.tapLine("SubagentFloatingCapsule.kt", 4)
                val content: @Composable () -> Unit = { PRInlineReviewScreen(vm, Modifier.statusBarsPadding()) }
                content
            },
            "pr-comment-sheet" to {
                val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
                vm.loadReview("git:branch-range", "Changes", listOf(ReviewDiffParser.parseFilePatch("f1", "SubagentFloatingCapsule.kt", demoPatch)))
                vm.tapLine("SubagentFloatingCapsule.kt", 3)
                vm.updateComment("Keep one capsule shape here.")
                val content: @Composable () -> Unit = { PRInlineReviewScreen(vm, Modifier.statusBarsPadding()) }
                content
            },
            "decision-history" to {
                val studio = PreviewReviewDecisionsRepository.samplePage().items.single()
                val mini = studio.copy(environmentId = "env-mini", host = "mini", title = "Ship it?", context = "Release cut")
                val vm = ReviewAndDecisionsViewModel(
                    PreviewReviewDecisionsRepository(DecisionHistoryPage(listOf(studio, mini))),
                    listOf(DecisionEnvironment("env-studio", "Studio"), DecisionEnvironment("env-mini", "Mac mini")),
                )
                val content: @Composable () -> Unit = {
                    DecisionHistoryScreen(vm, onBack = {}, onPairMachine = {}, modifier = Modifier.statusBarsPadding())
                }
                content
            },
            "cloud-account-run" to {
                val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())
                vm.loadCloudRun("thr-preview")
                val content: @Composable () -> Unit = { CloudWorkspacesScreen(vm, onOpenUrl = {}, modifier = Modifier.statusBarsPadding(), threadId = "thr-preview") }
                content
            },
            "projects-manager" to {
                val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())
                val content: @Composable () -> Unit = { ProjectsManagerScreen(vm, Modifier.statusBarsPadding()) }
                content
            },
            "projects-remove-confirm" to {
                val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())
                vm.loadProjects()
                idle()
                vm.uiState.value.projects.firstOrNull()?.let { vm.requestRemoval(it.id) }
                idle()
                val content: @Composable () -> Unit = { ProjectsManagerScreen(vm, Modifier.statusBarsPadding()) }
                content
            },
            "qr-approval-mesh" to {
                val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(), signer = UnavailableApprovalSigner)
                vm.scanQr("goat2-approve:mesh/v1?c=$c22&p=$p43&m=mesh-1&a=studio&r=$r16&e=${nowSec + 90}")
                idle()
                vm.updateCode("482913")
                val content: @Composable () -> Unit = {
                    val s by vm.uiState.collectAsState()
                    QrApprovalSheet(s.qr, vm::updateCode, vm::approveQr, vm::closeQr, vm::requestApprovalKeyBinding, vm::selectHost)
                }
                content
            },
            "qr-approval-web" to {
                val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(), signer = UnavailableApprovalSigner)
                vm.scanQr("goat2-approve:web/v1?s=$r16&n=$c22&p=$p43&o=https%3A%2F%2Fapp.trygoat.ai&e=${nowSec + 60}")
                idle()
                val content: @Composable () -> Unit = {
                    val s by vm.uiState.collectAsState()
                    QrApprovalSheet(s.qr, vm::updateCode, vm::approveQr, vm::closeQr, vm::requestApprovalKeyBinding, vm::selectHost)
                }
                content
            },
            "incoming-share" to {
                val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
                    override suspend fun pendingShares(ingestNative: Boolean): Result<List<IncomingShareDraft>> =
                        if (ingestNative) Result.failure(IllegalStateException("The shared content is not supported by the composer."))
                        else Result.success(emptyList())
                }
                val vm = CloudAndProjectsViewModel(repo)
                val content: @Composable () -> Unit = {
                    IncomingShareHandoff(vm, draftOpen = false) { error("No draft on failed import") }
                }
                content
            },
        )
    }

    @Test
    fun rendersEveryWave12GScreenInLightAndDark() {
        val outDir = System.getenv("W12G_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        Assume.assumeTrue("set W12G_RENDER_DIR to write headless renders", outDir != null)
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
                File(outDir, "w12g-$name-$suffix.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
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
