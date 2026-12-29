package si.goat.mobile.contactsheet

import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.FakeFolderHost
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.newtask.FleetClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams

/** A folder on a relayed machine needs its full path, and no other computer is asked. */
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

    private fun open(client: GoatCoreClient, dark: Boolean, machine: String): NewTaskUiSession {
        val session = NewTaskUiSession(ui, client, dark)
        session.nav.navigate(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("machine" to machine))))
        ui.settle()
        return session
    }

    /** One test method: Compose's main dispatcher keeps the first test's Choreographer (see WorkspaceNavigationRobolectricTest). */
    @Test
    fun aFolderIsFoundByTappingTypingAndSearching() {
        relayedMachineTakesAFullPath()
    }

    private fun relayedMachineTakesAFullPath() {
        val client = FolderClient()
        val session = open(client, dark = false, machine = FleetClient.STUDIO)
        ui.click("Folder path")
        ui.assertShows("This phone cannot list or check the folders on")
        ui.typeInto("Full folder path", "~/app")
        ui.click("Start here · app")
        ui.assertShows("Enter the full path, starting with /")
        ui.typeInto("Full folder path", "/srv/app")
        ui.click("Start here · app")
        assertEquals("goat2-folder:/srv/app", session.draft().projectId)
        assertEquals("no other computer is asked", emptyList<String?>(), client.browsed)
        session.close()
    }
}
