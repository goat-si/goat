package si.goat.mobile.contactsheet

import android.content.res.Resources
import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.FakeFolderHost
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.newtask.FleetClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams

/**
 * Android .33 lane L7: Choose project > Folder path in the running app, over the folders of one computer. Images of
 * each step land in build/outputs/folder-browser/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskFolderBrowserRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    /** The preview's machines, with the folders of a real computer behind them. */
    private class FolderClient(private val base: FleetClient = FleetClient()) : GoatCoreClient by base, LiveViewHostRpc {
        val host = FakeFolderHost()
        val browsed = mutableListOf<String?>()

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            browsed += environmentId
            return when (method) {
                "browse_directory" -> when (val res = host.browse(params.getString("partialPath"))) {
                    is CoreValueResult.Failure -> res
                    is CoreValueResult.Success -> CoreValueResult.Success(
                        JSONObject().put(
                            "directoryBrowse",
                            JSONObject().put("parentPath", res.value.currentDir)
                                .put("entries", JSONArray(res.value.entries.map { JSONObject().put("name", it.name).put("fullPath", it.fullPath) })),
                        ).toString(),
                    )
                }
                "create_directory" -> when (val res = host.create(params.getString("parentPath"), params.getString("name"))) {
                    is CoreValueResult.Failure -> res
                    is CoreValueResult.Success -> CoreValueResult.Success(
                        JSONObject().put("directoryCreated", JSONObject().put("name", res.value.name).put("fullPath", res.value.fullPath)).toString(),
                    )
                }
                else -> CoreValueResult.Failure("not here")
            }
        }

        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? = null
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    /** The pause before a typed path is looked up runs on the real clock, which no frame moves on. */
    private fun waitFor(label: String) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!ui.isShowing(label) && System.nanoTime() < deadline) {
            Thread.sleep(20) // discipline-allow: test-fixed-sleep poll step of a bounded wait for a condition
            ui.settle(millis = 50)
        }
        ui.assertShows(label)
    }

    private fun shot(name: String) {
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File("build/outputs/folder-browser/$name.png"))
    }

    private fun open(client: GoatCoreClient, dark: Boolean, machine: String): NewTaskUiSession {
        val session = NewTaskUiSession(ui, client, dark)
        session.nav.navigate(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("machine" to machine))))
        ui.settle()
        return session
    }

    /** One test method: Compose's main dispatcher keeps the first test's Choreographer (see WorkspaceNavigationRobolectricTest). */
    @Test
    fun aFolderIsFoundByTappingTypingAndSearching() {
        for (dark in listOf(false, true)) browseAndStart(dark)
        relayedMachineTakesAFullPath()
        smallKoreanPhoneWithLargeText()
    }

    private fun browseAndStart(dark: Boolean) {
        val theme = if (dark) "dark" else "light"
        val client = FolderClient()
        val session = open(client, dark, "host-mac-lan")
        ui.click("Folder path")
        ui.assertShows("Developer")
        assertEquals(listOf<String?>("host-mac-lan"), client.browsed.distinct())
        shot("home-$theme")

        ui.click("Developer")
        ui.click("new")
        ui.assertShows("700_projects")
        shot("drill-$theme")
        ui.click("Parent folder, ~/Developer")
        ui.assertShows("Start here · Developer")

        ui.typeInto("Folder name or path", "~/Developer/new/700_projects/CLI")
        waitFor("CLI-tools")
        ui.assertShows("~/Developer/new/700_projects")
        shot("path-$theme")
        ui.typeInto("Folder name or path", "~/Developer/gone")
        waitFor("No folder matches “~/Developer/gone”")
        ui.click("Start here · gone")
        ui.assertShows("“~/Developer/gone” does not exist on")
        shot("missing-$theme")

        ui.typeInto("Folder name or path", "~/Developer/new/700_projects/")
        waitFor("cli-jaw")
        ui.click("cli-jaw")
        ui.assertShows("No folders to show in cli-jaw")
        shot("empty-$theme")
        ui.click("700_projects")
        ui.typeInto("Folder name or path", "CLI")
        assertTrue("a name filter keeps the other folders out", !ui.isShowing("web"))
        shot("filter-$theme")
        ui.click("cli-jaw")

        ui.click("New folder")
        ui.typeInto("Folder name", "fresh")
        shot("new-folder-$theme")
        ui.click("Create")
        ui.assertShows("Start here · fresh")
        ui.click("cli-jaw")
        ui.click("Start here · cli-jaw")
        assertEquals("goat2-folder:/Users/jun/Developer/new/700_projects/cli-jaw", session.draft().projectId)
        assertEquals("host-mac-lan", session.draft().environmentId)
        ui.assertAbsent("Start here")
        shot("draft-$theme")
        session.close()
    }

    private fun relayedMachineTakesAFullPath() {
        val client = FolderClient()
        val session = open(client, dark = false, machine = FleetClient.STUDIO)
        ui.click("Folder path")
        ui.assertShows("This phone cannot list or check the folders on")
        ui.typeInto("Full folder path", "~/app")
        ui.click("Start here · app")
        ui.assertShows("Enter the full path, starting with /")
        shot("relayed-light")
        ui.typeInto("Full folder path", "/srv/app")
        ui.click("Start here · app")
        assertEquals("goat2-folder:/srv/app", session.draft().projectId)
        assertEquals("no other computer is asked", emptyList<String?>(), client.browsed)
        session.close()
    }

    private fun smallKoreanPhoneWithLargeText() {
        RuntimeEnvironment.setQualifiers("ko-w320dp-h568dp-xhdpi")
        RuntimeEnvironment.setFontScale(1.8f)
        val session = open(FolderClient(), dark = true, machine = "host-mac-lan")
        ui.click("폴더 경로")
        ui.click("Developer")
        ui.click("new")
        ui.click("700_projects")
        ui.assertShows("여기서 시작 · 700_projects")
        shot("small-large-text-ko-dark")
        ui.typeInto("폴더 이름 또는 경로", "~/Developer/gone/x")
        waitFor("“~/Developer/gone/x” 폴더가")
        val height = Resources.getSystem().displayMetrics.heightPixels
        assertTrue("the button stays on screen", ui.bottomOf("여기서 시작 · x") <= height)
        shot("small-large-text-missing-ko-dark")
        session.close()
    }
}
