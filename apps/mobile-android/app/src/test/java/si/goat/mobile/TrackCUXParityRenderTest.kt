package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import java.time.Duration
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.rpc.FeedPlanStep
import si.goat.mobile.core.rpc.FeedPlanStepStatus
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderApprovalOption
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.detail.ThreadAutoReviewBadge
import si.goat.mobile.features.threads.detail.ThreadAutoReviewDecision
import si.goat.mobile.features.threads.detail.ThreadHeaderBar
import si.goat.mobile.features.threads.detail.ThreadPendingApprovalCard
import si.goat.mobile.features.threads.detail.ThreadPlanSteps
import si.goat.mobile.features.threads.detail.ThreadTaskStatus
import si.goat.mobile.features.threads.detail.ThreadTaskStep
import si.goat.mobile.features.threads.detail.ThreadTasksPresentation
import si.goat.mobile.features.threads.detail.ThreadTasksProgressBanner
import si.goat.mobile.features.threads.detail.ThreadWorkLogMetrics
import si.goat.mobile.features.threads.resolveApprovalPresentation

/** Headless Compose Light + Dark evidence for Track C UX Parity (`acceptAlways`, `autoReview`, `todo_list`). */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "en-rUS-w411dp-h891dp-xhdpi")
class TrackCUXParityRenderTest {

    @Test
    fun trackCUXSurfacesLightAndDark() {
        val approval = PendingApproval(
            requestId = "req-track-c",
            kind = ProviderRequestKind.COMMAND,
            appName = "Run a command",
            detail = "cargo test --locked -p goat2-client-core",
            reason = null,
            options = listOf(
                ProviderApprovalOption(ProviderApprovalDecision.ACCEPT, "Allow once"),
                ProviderApprovalOption(ProviderApprovalDecision.ACCEPT_FOR_SESSION, "Always allow this session"),
                ProviderApprovalOption(ProviderApprovalDecision.ACCEPT_ALWAYS, "Always allow"),
                ProviderApprovalOption(ProviderApprovalDecision.DECLINE, "Decline"),
            ),
        )
        val planSteps = listOf(
            FeedPlanStep("Project acceptAlways capability", FeedPlanStepStatus.COMPLETED),
            FeedPlanStep("Render autoReview monochrome badge", FeedPlanStepStatus.RUNNING),
            FeedPlanStep("Verify todo_list persistence across reloads", FeedPlanStepStatus.PENDING),
        )
        val tasks = ThreadTasksPresentation(
            steps = listOf(
                ThreadTaskStep("s1", "Project acceptAlways capability", ThreadTaskStatus.COMPLETED),
                ThreadTaskStep("s2", "Render autoReview monochrome badge", ThreadTaskStatus.RUNNING),
                ThreadTaskStep("s3", "Verify todo_list persistence across reloads", ThreadTaskStatus.PENDING),
            ),
            completed = 1,
            currentStep = "Render autoReview monochrome badge",
        )
        renderLightAndDark("android-track-c-ux-parity") {
            ThreadHeaderBar(
                title = "Track C UX Parity",
                subtitle = "goat · mbp-hub",
                onNavigateBack = {},
                directActions = emptyList(),
                menuItems = emptyList(),
                autoReviewActive = true,
                windowInsets = WindowInsets(0, 0, 0, 0),
            )
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "Ran cargo test -p goat2-client-core",
                        style = ThreadWorkLogMetrics.LabelStyle,
                        color = GoatTheme.colors.foregroundMuted,
                    )
                    ThreadAutoReviewBadge(decision = ThreadAutoReviewDecision.APPROVED)
                }
                ThreadPlanSteps(planSteps)
                ThreadTasksProgressBanner(tasks = tasks)
                ThreadPendingApprovalCard(
                    approval = approval,
                    presentation = resolveApprovalPresentation(approval),
                    canOperateThread = true,
                    responding = false,
                    closed = false,
                    onRespond = {},
                )
            }
        }
    }

    private fun renderLightAndDark(name: String, content: @Composable () -> Unit) {
        for (dark in listOf(false, true)) {
            RuntimeEnvironment.setQualifiers("+en-rUS")
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            try {
                controller.get().setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Column(
                            Modifier.fillMaxSize().background(GoatTheme.colors.screen),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) { content() }
                    }
                }
                repeat(6) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100)) }
                val root = (controller.get().findViewById<View>(android.R.id.content) as ViewGroup).getChildAt(0)
                assertTrue("Nothing was drawn", root.width > 0 && root.height > 0)
                val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
                root.draw(Canvas(bitmap))
                System.getenv("ANDROID_TRACK_C_RENDER_DIR")?.let { dir ->
                    File(dir).mkdirs()
                    File(dir, "headless-$name-${if (dark) "dark" else "light"}.png").outputStream().use {
                        bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)
                    }
                }
            } finally {
                controller.pause().stop().destroy()
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            }
        }
    }
}
