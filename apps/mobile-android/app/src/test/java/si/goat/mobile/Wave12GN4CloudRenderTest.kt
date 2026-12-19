package si.goat.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.cloudprojects.CloudAccountSnapshot
import si.goat.mobile.features.cloudprojects.CloudAndProjectsViewModel
import si.goat.mobile.features.cloudprojects.CloudProjectsRepository
import si.goat.mobile.features.cloudprojects.CloudRunCard
import si.goat.mobile.features.cloudprojects.CloudRunPhase
import si.goat.mobile.features.cloudprojects.CloudRunPresenter
import si.goat.mobile.features.cloudprojects.CloudRunStage
import si.goat.mobile.features.cloudprojects.CloudRunStageStatus
import si.goat.mobile.features.cloudprojects.CloudRunStatusCard
import si.goat.mobile.features.cloudprojects.GoatAccountCallbacks
import si.goat.mobile.features.cloudprojects.GoatAccountCard
import si.goat.mobile.features.cloudprojects.IncomingShareDraft
import si.goat.mobile.features.cloudprojects.IncomingShareHandoff
import si.goat.mobile.features.cloudprojects.PreviewCloudProjectsRepository
import si.goat.mobile.features.cloudprojects.ProjectOverviewFilterLogic
import si.goat.mobile.features.cloudprojects.ProvideQrApprovalLauncher
import si.goat.mobile.features.cloudprojects.ThreadCloudRunStatusCard
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.pairing.LocalQrApprovalLauncher
import si.goat.mobile.ui.features.pairing.QrApprovalLaunch
import si.goat.mobile.ui.features.pairing.QrApprovalLauncher

/**
 * Headless Light/Dark renders for Wave 12G N4 Cloud, Projects, QR Approval & Incoming Share:
 * - Project overview (`SettingsProjectOverview`): populated (Rename/Organize/Checkouts/Actions/Danger),
 *   scope filter menu open, `'Choose a project...'` empty state, and removal confirm dialog
 * - `GoatAccountCard` (signed in, signed out)
 * - `CloudRunStatusCard` (running, finished with actions wrapping in `FlowRow`)
 * - QR approval opened through `ProvideQrApprovalLauncher` from a scanned mesh QR (review state)
 *   and web QR flow
 * - Incoming-share import failure alert
 *
 * Skipped unless `W12G_RENDER_DIR` is set.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class Wave12GN4CloudRenderTest {

    private val qrHash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
    private val qrChallenge = "abcdefghijklmnopqrstuv"
    private val qrRequestId = "req_1234567890ab"

    @Test
    fun rendersProjectOverviewStatesInLightAndDark() {
        val outDir = Wave12GN4RenderHarness.requireRenderDir()
        renderProjectOverviewPopulated(outDir)
        renderProjectOverviewActionsDanger(outDir)
        renderProjectOverviewFilterMenu(outDir)
        renderProjectOverviewChooseProject(outDir)
        renderProjectOverviewRemoveConfirm(outDir)
    }

    @Test
    fun rendersCloudAccountAndRunCardsInLightAndDark() {
        val outDir = Wave12GN4RenderHarness.requireRenderDir()
        renderGoatAccountSignedIn(outDir)
        renderGoatAccountSignedOut(outDir)
        renderCloudRunRunning(outDir)
        renderCloudRunFinishedActions(outDir)
    }

    @Test
    fun rendersQrApprovalAndIncomingShareInLightAndDark() {
        val outDir = Wave12GN4RenderHarness.requireRenderDir()
        renderQrApprovalMeshViaProvider(outDir)
        renderQrApprovalWebViaProvider(outDir)
        renderIncomingShareImportFailure(outDir)
    }

    private fun renderProjectOverviewPopulated(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "project-overview-populated",
            route = route,
            afterSettle = {
                assertShows("Project overview")
                assertShows("Organize")
                assertShows("Checkouts")
                assertShows("Danger")
            },
        )
    }

    private fun renderProjectOverviewActionsDanger(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "project-overview-actions-danger",
            route = route,
            afterSettle = {
                assertShows("Project overview")
                scrollVerticalBy(1_600f)
                assertShows("Actions")
                assertShows("Danger")
                assertShows("Remove this project everywhere")
            },
        )
    }

    private fun renderProjectOverviewFilterMenu(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "project-overview-filter-menu",
            route = route,
            afterSettle = {
                assertShows("Project overview")
                click(ProjectOverviewFilterLogic.FILTER_ACCESSIBILITY_LABEL)
                assertShows("Settings scope")
                assertShows("All environments")
            },
        )
    }

    private fun renderProjectOverviewChooseProject(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "project-overview-choose-project",
            route = route,
            afterSettle = {
                click(ProjectOverviewFilterLogic.FILTER_ACCESSIBILITY_LABEL)
                click("goat")
                click("All projects")
                assertShows("Choose a project with the filter above")
            },
        )
    }

    private fun renderProjectOverviewRemoveConfirm(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsProjectOverview))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "project-overview-remove-confirm",
            route = route,
            afterSettle = {
                assertShows("Remove this project everywhere")
                click("Remove this project everywhere")
                assertShows("Cancel")
            },
        )
    }

    private fun renderGoatAccountSignedIn(outDir: File) {
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "cloud-account-signed-in",
            afterSettle = {
                assertShows("jun@trygoat.ai")
                assertShows("MacBook Pro")
                assertShows("Sign out")
            },
        ) {
            val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    Column(
                        modifier = Modifier.fillMaxSize().statusBarsPadding().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        GoatAccountCard(vm)
                    }
                }
            }
            content
        }
    }

    private fun renderGoatAccountSignedOut(outDir: File) {
        val callbacks = GoatAccountCallbacks(
            onSignIn = {},
            onSignOut = {},
            onRequestMachine = {},
            onContinueSignIn = {},
            onTryAgain = {},
            onCancelSignIn = {},
        )
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "cloud-account-signed-out",
            afterSettle = {
                assertShows("Continue with Google")
            },
        ) {
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    Column(
                        modifier = Modifier.fillMaxSize().statusBarsPadding().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        GoatAccountCard(
                            snapshot = CloudAccountSnapshot(),
                            callbacks = callbacks,
                        )
                    }
                }
            }
            content
        }
    }

    private fun renderCloudRunRunning(outDir: File) {
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "cloud-run-running",
            afterSettle = {
                assertShows("Codex is working")
                assertShows("Run in the cloud")
                assertShows("Open in Codex")
            },
        ) {
            val vm = CloudAndProjectsViewModel(PreviewCloudProjectsRepository())
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    Column(
                        modifier = Modifier.fillMaxSize().statusBarsPadding().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        ThreadCloudRunStatusCard(
                            threadId = "thr-preview",
                            viewModel = vm,
                            onOpenUrl = {},
                        )
                    }
                }
            }
            content
        }
    }

    private fun renderCloudRunFinishedActions(outDir: File) {
        val succeeded = CloudRunCard(
            provider = "Claude Code",
            phase = CloudRunPhase.SUCCEEDED,
            title = CloudRunPresenter.headline("Claude Code", CloudRunPhase.SUCCEEDED),
            message = "Updated Wave 12G mounts and verified unit tests.",
            stages = listOf(
                CloudRunStage("prepare", "Prepare launch", CloudRunStageStatus.DONE),
                CloudRunStage("run", "Run in the cloud", CloudRunStageStatus.DONE),
                CloudRunStage("result", "Pull request ready", CloudRunStageStatus.DONE),
            ),
            startedAtMs = 1_700_000_000_000L,
            endedAtMs = 1_700_000_142_000L,
            taskUrl = "https://cloud.example/t/2",
            prUrl = "https://github.com/goat-si/goat/pull/6580",
            hasRetryMetadata = true,
            canOperate = true,
            retryAllowed = true,
        )
        val failedWithRetry = CloudRunCard(
            provider = "OpenAI Codex Cloud",
            phase = CloudRunPhase.FAILED,
            title = CloudRunPresenter.headline("OpenAI Codex Cloud", CloudRunPhase.FAILED),
            message = "Build timed out while running Gradle verification.",
            stages = listOf(
                CloudRunStage("prepare", "Prepare launch", CloudRunStageStatus.DONE),
                CloudRunStage("run", "Run in the cloud", CloudRunStageStatus.FAILED),
            ),
            startedAtMs = 1_700_000_000_000L,
            endedAtMs = 1_700_000_215_000L,
            taskUrl = "https://cloud.example/t/3",
            prUrl = "https://github.com/goat-si/goat/pull/6581",
            hasRetryMetadata = true,
            canOperate = true,
            retryAllowed = true,
        )
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "cloud-run-finished-actions",
            afterSettle = {
                assertShows("Claude Code finished")
                assertShows("Retry")
                assertShows("Open pull request")
                assertShows("Open in OpenAI Codex Cloud")
            },
        ) {
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    Column(
                        modifier = Modifier.fillMaxSize().statusBarsPadding().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        CloudRunStatusCard(
                            card = succeeded,
                            canRetry = true,
                            onRetry = {},
                            onOpenUrl = {},
                        )
                        CloudRunStatusCard(
                            card = failedWithRetry,
                            canRetry = failedWithRetry.canRetry,
                            onRetry = {},
                            onOpenUrl = {},
                        )
                    }
                }
            }
            content
        }
    }

    private fun renderQrApprovalMeshViaProvider(outDir: File) {
        val nowSec = System.currentTimeMillis() / 1000L
        val meshQr = "goat2-approve:mesh/v1?c=$qrChallenge&p=$qrHash&m=mesh-1&a=studio&r=$qrRequestId&e=${nowSec + 90L}"
        var launcher: QrApprovalLauncher? = null
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "qr-approval-mesh-review",
            afterSettle = {
                assertNotNull("ProvideQrApprovalLauncher must provide LocalQrApprovalLauncher", launcher)
                assertEquals(QrApprovalLaunch.Opened, launcher!!.open(meshQr))
                Wave12GN4RenderHarness.settle()
                assertShows("Approve new computer")
                assertShows("Mac Studio")
                assertShows("Approve with Biometrics")
            },
        ) {
            launcher = null
            val coreClient = PreviewGoatCoreClient()
            val navigator = Wave12GN4RenderHarness.workspaceNavigator(coreClient)
            val content: @Composable () -> Unit = {
                ProvideQrApprovalLauncher(coreClient = coreClient) {
                    launcher = LocalQrApprovalLauncher.current
                    GoatNavigationHost(navigator = navigator) {}
                }
            }
            content
        }
    }

    private fun renderQrApprovalWebViaProvider(outDir: File) {
        val nowSec = System.currentTimeMillis() / 1000L
        val webQr = "goat2-approve:web/v1?s=$qrRequestId&n=$qrChallenge&p=$qrHash&o=https%3A%2F%2Fapp.trygoat.ai&e=${nowSec + 60L}"
        var launcher: QrApprovalLauncher? = null
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "qr-approval-web-review",
            afterSettle = {
                assertNotNull("ProvideQrApprovalLauncher must provide LocalQrApprovalLauncher", launcher)
                assertEquals(QrApprovalLaunch.Opened, launcher!!.open(webQr))
                Wave12GN4RenderHarness.settle()
                assertShows("Approve temporary web login")
                assertShows("https://app.trygoat.ai")
                assertShows("Approve Temporary Web Access")
            },
        ) {
            launcher = null
            val coreClient = PreviewGoatCoreClient()
            val navigator = Wave12GN4RenderHarness.workspaceNavigator(coreClient)
            val content: @Composable () -> Unit = {
                ProvideQrApprovalLauncher(coreClient = coreClient) {
                    launcher = LocalQrApprovalLauncher.current
                    GoatNavigationHost(navigator = navigator) {}
                }
            }
            content
        }
    }

    private fun renderIncomingShareImportFailure(outDir: File) {
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "incoming-share-error",
            afterSettle = {
                assertShows("Could not import shared content")
                assertShows("The shared content is not supported by the composer.")
                assertShows("Dismiss")
                assertShows("Retry")
            },
        ) {
            val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
                override suspend fun pendingShares(ingestNative: Boolean): Result<List<IncomingShareDraft>> =
                    if (ingestNative) {
                        Result.failure(IllegalStateException("The shared content is not supported by the composer."))
                    } else {
                        Result.success(emptyList())
                    }
            }
            val vm = CloudAndProjectsViewModel(repo)
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                GoatNavigationHost(navigator = navigator) {
                    IncomingShareHandoff(vm, draftOpen = false) {
                        error("No draft expected on failed import")
                    }
                }
            }
            content
        }
    }
}
