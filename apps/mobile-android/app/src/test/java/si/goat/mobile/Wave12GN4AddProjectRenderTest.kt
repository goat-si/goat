package si.goat.mobile

import java.io.File
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.AddProjectEnvironmentOption
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams

/**
 * Headless Light/Dark renders for Wave 12G N4 Add Project screens (row U7-25), rendered inside
 * `GoatNavigationHost` with `registerWorkspaceDestinations` so all `canOpen`-gated rows and
 * buttons (`New project`, `Local folder`, `GitHub repository`, `Lookup repository`, `Connect hub`)
 * render as in the live app:
 * - `AddProject` (source selection)
 * - `AddProjectRepository` (GitHub repository lookup)
 * - `AddProjectDestination` (clone destination + folder browser)
 * - `AddProjectLocal` (local folder browse)
 * - `AddProjectNew` (new Git repository + private repo publish switch)
 * - `Environment unavailable` state (`Connect hub` gated by `ConnectionsNew`)
 *
 * Skipped unless `W12G_RENDER_DIR` is set.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class Wave12GN4AddProjectRenderTest {

    @Test
    fun rendersAddProjectScreensInLightAndDark() {
        val outDir = Wave12GN4RenderHarness.requireRenderDir()
        renderAddProjectSource(outDir)
        renderAddProjectRepository(outDir)
        renderAddProjectDestination(outDir)
        renderAddProjectLocal(outDir)
        renderAddProjectNew(outDir)
        renderAddProjectEnvironmentUnavailable(outDir)
    }

    private fun renderAddProjectSource(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "add-project-source",
            route = GoatRoute.AddProject(),
            afterSettle = {
                assertShows("Add project")
                assertShows("Environments")
                assertShows("New project")
                assertShows("Local folder")
                assertShows("GitHub repository")
                assertShows("GitLab repository")
            },
        )
    }

    private fun renderAddProjectRepository(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "add-project-repository",
            route = GoatRoute.AddProjectRepository(
                GoatRouteParams(
                    mapOf(
                        "environmentId" to "env-mbp",
                        "source" to "github",
                    ),
                ),
            ),
            afterSettle = {
                assertShows("GitHub")
                assertShows("Lookup repository")
            },
        )
    }

    private fun renderAddProjectDestination(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "add-project-destination",
            route = GoatRoute.AddProjectDestination(
                GoatRouteParams(
                    mapOf(
                        "environmentId" to "env-mbp",
                        "source" to "github",
                        "remoteUrl" to "https://github.com/goat-si/goat.git",
                        "repositoryTitle" to "goat-si/goat",
                        "repositoryName" to "goat",
                    ),
                ),
            ),
            afterSettle = {
                assertShows("Clone destination")
                assertShows("goat-si/goat")
                assertShows("Clone project")
            },
        )
    }

    private fun renderAddProjectLocal(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "add-project-local",
            route = GoatRoute.AddProjectLocal(
                GoatRouteParams(mapOf("environmentId" to "env-mbp")),
            ),
            afterSettle = {
                assertShows("Local folder")
                assertShows("Add project")
                assertShows("goat")
                assertShows("docs")
            },
        )
    }

    private fun renderAddProjectNew(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "add-project-new",
            route = GoatRoute.AddProjectNew(
                GoatRouteParams(mapOf("environmentId" to "env-mbp")),
            ),
            afterSettle = {
                assertShows("New project")
                assertShows("Create private repository on GitHub")
                assertShows("Create project")
                assertShows("Add existing project")
            },
        )
    }

    private fun renderAddProjectEnvironmentUnavailable(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "add-project-env-unavailable",
            route = GoatRoute.AddProject(),
            coreClientFactory = { EmptyAddProjectEnvironmentsCoreClient() },
            afterSettle = {
                assertShows("Environment unavailable")
                assertShows("Start or reconnect an environment before adding a project.")
                assertShows("Connect hub")
            },
        )
    }
}

private class EmptyAddProjectEnvironmentsCoreClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    override suspend fun loadAddProjectEnvironments(): CoreValueResult<List<AddProjectEnvironmentOption>> =
        CoreValueResult.Success(emptyList())
}
