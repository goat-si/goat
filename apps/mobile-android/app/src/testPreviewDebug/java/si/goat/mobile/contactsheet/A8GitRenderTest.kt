package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.GitBranchPage
import si.goat.mobile.features.git.GitRefKind
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.git.PreviewGitHostCalls
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.git.GitActionNotification
import si.goat.mobile.features.git.GitActionProgressOverlay
import si.goat.mobile.features.git.GitActionStateStore
import si.goat.mobile.features.git.GitBranchesDestination
import si.goat.mobile.features.git.GitCommitDestination
import si.goat.mobile.features.git.GitConfirmDestination
import si.goat.mobile.features.git.GitOverviewDestination
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import java.io.File
import java.time.Duration

/**
 * Headless Light and Dark render evidence for every Git sheet and state (lane A8, U5-22 / U5-23 / TICKET-38).
 * Writes PNGs to `build/outputs/a8-evidence/git/<screen>-<state>-<light|dark>.png`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class A8GitRenderTest {
    private val ui = ComposeWindowDriver()
    private val outDir = File("build/outputs/a8-evidence/git")

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    // The running toast's spinner animates every frame; with Robolectric's unpaused Choreographer looper.idle() would
    // spin until the heap runs out. Paused, frames advance only in ComposeWindowDriver.settle().
    @Before
    fun pauseChoreographer() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun cleanup() {
        ShadowChoreographer.reset()
        GitActionStateStore.clearAllForTest()
        removeWindowsExcept(keep = null)
    }

    @Test
    fun renderAllGitSheetsAndStatesLightAndDark() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()

        val preview = PreviewGoatCoreClient()
        val loadingClient = LoadingGitClient(preview)

        fun renderPair(
            fileStem: String,
            expectedText: String,
            prepare: () -> Unit = {},
            content: @Composable () -> Unit,
        ) {
            listOf(false to "light", true to "dark").forEach { (dark, mode) ->
                GitActionStateStore.clearAllForTest()
                prepare()
                val registry = GoatDestinationRegistry().apply {
                    register(GoatRouteName.GitOverview) { Text("Overview") }
                    register(GoatRouteName.GitCommit) { Text("Commit") }
                    register(GoatRouteName.GitBranches) { Text("Branches") }
                    register(GoatRouteName.GitConfirm) { Text("Confirm") }
                    register(GoatRouteName.ThreadReview) { Text("Review") }
                }
                val navigator = GoatNavigator(GoatNavigationState(), registry)
                activity.setContent {
                    key(fileStem, mode) {
                        GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .background(GoatTheme.colors.screen),
                                    contentAlignment = Alignment.BottomCenter,
                                ) {
                                    Surface(
                                        modifier = Modifier.fillMaxWidth(),
                                        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
                                        color = GoatTheme.colors.card,
                                    ) {
                                        content()
                                    }
                                }
                            }
                        }
                    }
                }
                ui.settle()
                ui.assertShows(expectedText)
                val decor = activity.window.decorView
                val bmp = ui.render(decor.width.coerceAtLeast(822), decor.height.coerceAtLeast(1782))
                ui.writePng(bmp, File(outDir, "$fileStem-$mode.png"))
            }
        }

        // Lane A7's preview pull request store knows env-office; the linked pull requests come from it (N8-501).
        val env = "env-office"

        // 1. GitOverview states
        renderPair("overview-loading", "Loading branch status") {
            GitOverviewDestination(GoatRoute.GitOverview(GoatThreadRef(env, "loading-thread")), loadingClient)
        }
        renderPair("overview-clean", "Clean") {
            GitOverviewDestination(
                GoatRoute.GitOverview(GoatThreadRef(env, PreviewGitHostCalls.PREVIEW_THREAD_CLEAN)),
                preview,
            )
        }
        renderPair("overview-dirty", "3 files changed") {
            GitOverviewDestination(
                GoatRoute.GitOverview(GoatThreadRef(env, "thread-dirty-demo")),
                preview,
            )
        }
        renderPair("overview-ahead-behind", "Pull latest") {
            GitOverviewDestination(
                GoatRoute.GitOverview(GoatThreadRef(env, PreviewGitHostCalls.PREVIEW_THREAD_AHEAD_BEHIND)),
                preview,
            )
        }
        renderPair("overview-failure", "Host unreachable") {
            GitOverviewDestination(
                GoatRoute.GitOverview(GoatThreadRef(env, PreviewGitHostCalls.PREVIEW_THREAD_FAILURE)),
                preview,
            )
        }

        // 2. GitCommit states
        renderPair("commit-dirty", "Changed files") {
            GitCommitDestination(
                GoatRoute.GitCommit(GoatThreadRef(env, "thread-dirty-demo")),
                preview,
            )
        }
        renderPair("commit-default-branch", "You\u2019re on the default branch") {
            GitCommitDestination(
                GoatRoute.GitCommit(GoatThreadRef(env, PreviewGitHostCalls.PREVIEW_THREAD_DEFAULT_BRANCH)),
                preview,
            )
        }
        val commitFailRef = GoatThreadRef(env, "thread-dirty-demo")
        renderPair(
            fileStem = "commit-failure",
            expectedText = "Pre-commit hook failed",
            prepare = {
                GitActionStateStore.showError(
                    commitFailRef,
                    "Pre-commit hook failed: lint errors in GitCommitScreen.kt",
                )
            },
        ) {
            GitCommitDestination(GoatRoute.GitCommit(commitFailRef), preview)
        }

        // 3. GitBranches states
        renderPair("branches-loaded", "Existing branches") {
            GitBranchesDestination(
                GoatRoute.GitBranches(GoatThreadRef(env, PreviewGitHostCalls.PREVIEW_THREAD_PAGINATED)),
                preview,
            )
        }
        renderPair("branches-loading", "Loading branches...") {
            GitBranchesDestination(
                GoatRoute.GitBranches(GoatThreadRef(env, "loading-branches")),
                loadingClient,
            )
        }
        renderPair("branches-failure", "Could not read branches") {
            GitBranchesDestination(
                GoatRoute.GitBranches(GoatThreadRef(env, PreviewGitHostCalls.PREVIEW_THREAD_FAILURE)),
                preview,
            )
        }

        // 4. GitConfirm per action
        val defaultRef = GoatThreadRef(env, PreviewGitHostCalls.PREVIEW_THREAD_DEFAULT_BRANCH)
        renderPair("confirm-push", "Push to default branch?") {
            GitConfirmDestination(GoatRoute.GitConfirm(defaultRef, confirmAction = "push"), preview)
        }
        renderPair("confirm-create-pr", "Push & create PR from default branch?") {
            GitConfirmDestination(GoatRoute.GitConfirm(defaultRef, confirmAction = "create_pr"), preview)
        }
        renderPair("confirm-commit-push", "Commit & push to default branch?") {
            GitConfirmDestination(GoatRoute.GitConfirm(defaultRef, confirmAction = "commit_push"), preview)
        }
        renderPair("confirm-commit-push-pr", "Commit, push & create PR from default branch?") {
            GitConfirmDestination(GoatRoute.GitConfirm(defaultRef, confirmAction = "commit_push_pr"), preview)
        }

        // 5. Thread-screen progress toast after a sheet closed (RN GitActionProgressOverlay)
        val toastRef = GoatThreadRef(env, "toast-thread")
        renderPair(
            "progress-running",
            "Pushing…",
            prepare = { GitActionStateStore.beginOperation(toastRef, "Pushing…") },
        ) { GitActionProgressOverlay(toastRef, preview, Modifier.padding(12.dp)) }
        renderPair(
            "progress-success-pr",
            "Open PR",
            prepare = {
                GitActionStateStore.resultDismissMs = Long.MAX_VALUE
                GitActionStateStore.showResult(
                    toastRef,
                    GitActionNotification(false, "Created PR #42", prUrl = "https://github.com/goat-si/goat/pull/42"),
                )
            },
        ) { GitActionProgressOverlay(toastRef, preview, Modifier.padding(12.dp)) }
        renderPair(
            "progress-error",
            "Dismiss message",
            prepare = { GitActionStateStore.showError(toastRef, "Push rejected: fetch first") },
        ) { GitActionProgressOverlay(toastRef, preview, Modifier.padding(12.dp)) }

        // 6. Interactive navigation & route-gating checks
        verifyInteractiveNavigation(activity, preview, env)

        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    private fun verifyInteractiveNavigation(
        activity: ComponentActivity,
        preview: PreviewGoatCoreClient,
        env: String,
    ) {
        GitActionStateStore.clearAllForTest()
        val ref = GoatThreadRef(env, "thread-nav-check")
        val restrictedRegistry = GoatDestinationRegistry().apply {
            register(GoatRouteName.GitOverview) { Text("Overview") }
            register(GoatRouteName.GitCommit) { Text("Commit") }
            register(GoatRouteName.GitBranches) { Text("Branches") }
            register(GoatRouteName.GitConfirm) { Text("Confirm") }
        }
        val restrictedNav = GoatNavigator(GoatNavigationState(), restrictedRegistry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                CompositionLocalProvider(LocalGoatNavigator provides restrictedNav) {
                    GitOverviewDestination(GoatRoute.GitOverview(ref), preview)
                }
            }
        }
        ui.settle()
        ui.assertShows("Branches & worktrees")
        // Review changes must be hidden when ThreadReview is not registered.
        val clickables = ui.describeClickables()
        org.junit.Assert.assertFalse(
            "Review changes must be hidden when ThreadReview is unregistered",
            clickables.contains("Review changes"),
        )
        // Clicking Commit pushes GitCommit.
        ui.click("Commit, 3 files changed")
        org.junit.Assert.assertEquals(GoatRoute.GitCommit(ref), restrictedNav.topRoute)
        restrictedNav.goBack()
        // Clicking Branches & worktrees pushes GitBranches.
        ui.click("Branches & worktrees, Switch branch, create branch, or move to a worktree")
        org.junit.Assert.assertEquals(GoatRoute.GitBranches(ref), restrictedNav.topRoute)

        // When ThreadReview IS registered, Review changes is shown and navigates to ThreadReview.
        val fullRegistry = GoatDestinationRegistry().apply {
            register(GoatRouteName.GitOverview) { Text("Overview") }
            register(GoatRouteName.GitCommit) { Text("Commit") }
            register(GoatRouteName.GitBranches) { Text("Branches") }
            register(GoatRouteName.GitConfirm) { Text("Confirm") }
            register(GoatRouteName.ThreadReview) { Text("Review") }
        }
        val fullNav = GoatNavigator(GoatNavigationState(), fullRegistry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                CompositionLocalProvider(LocalGoatNavigator provides fullNav) {
                    GitOverviewDestination(GoatRoute.GitOverview(ref), preview)
                }
            }
        }
        ui.settle()
        ui.click("Review changes, Inspect changes, uncommitted edits, and turn diffs")
        org.junit.Assert.assertEquals(GoatRoute.ThreadReview(ref), fullNav.topRoute)
    }
}

/** Wraps [PreviewGoatCoreClient] so status & branch loads stay pending to capture loading states. */
private class LoadingGitClient(
    private val delegate: PreviewGoatCoreClient,
) : GoatCoreClient by delegate {
    override suspend fun loadGitStatus(
        environmentId: String,
        threadId: String,
        refresh: Boolean,
    ): CoreValueResult<GitThreadStatusSnapshot> = kotlinx.coroutines.awaitCancellation()

    override suspend fun listGitBranches(
        environmentId: String,
        threadId: String,
        cursor: Int?,
        limit: Int,
        refKind: GitRefKind,
        refresh: Boolean,
    ): CoreValueResult<GitBranchPage> = kotlinx.coroutines.awaitCancellation()
}
