package si.goat.mobile

import android.content.Context
import androidx.compose.runtime.AbstractApplier
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composition
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.threads.newtask.DefaultMachineView
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskEntry
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NO_PROJECT_START_LOCATION_ID
import si.goat.mobile.features.threads.newtask.NewTaskSentStart
import si.goat.mobile.features.threads.newtask.OpenSuggestedProject
import si.goat.mobile.features.threads.newtask.defaultMachineRoute
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.features.threads.newtask.NewTaskRuntime
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence
import si.goat.mobile.features.threads.newtask.projectChooserScope
import si.goat.mobile.features.threads.newtask.rememberDefaultMachineView
import si.goat.mobile.features.threads.newtask.resolveNewTaskEntry
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/**
 * Android Beta .24 lane A1: New Task follows the settings the person chose. Every test sends the frames a computer
 * sends, uses the live client, and reads what the phone sends back, so a setting that is saved but not used fails.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta24NewTaskDefaultMachineTest {
    private val mainDispatcher = UnconfinedTestDispatcher()
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + mainDispatcher)

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
        LiveSettingsSuiteRuntimeBindings.attach(context, null)
        NewTaskRuntime(context, scope)
    }

    @After
    fun tearDown() {
        scope.cancel()
        LiveSettingsSuiteRuntimeBindings.appContext = null
        Dispatchers.resetMain()
    }

    /** The app connected to one computer, HUB, that relays STUDIO. */
    private inner class Phone {
        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { rpc ->
                when (rpc.method) {
                    "start_thread" -> true to """{"threadId":"thr-new"}"""
                    "get_machine_new_thread_options" -> if (studioOpens) true to studioOptions else false to """{"message":"Studio did not answer."}"""
                    else -> true to "{}"
                }
            }
        }
        var studioOpens = true
        val live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = mainDispatcher, applicationContext = context)
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(live, store, scope)

        init {
            connect(HUB, "Hub Mac")
            frame(providers())
        }

        fun connect(id: String, label: String) {
            bridge.emitChange(
                NativeClientChange(
                    revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id,
                    socketId = "sock-$id", attachmentEpoch = 1L, connected = true,
                ),
            )
            frame(JSONObject().put("type", "phone_hello").put("environmentId", id).put("label", label), id)
        }

        fun frame(json: JSONObject, env: String = HUB) = bridge.emitInboundFrame(env, "sock-$env", json.toString())

        fun settings(vararg values: Pair<String, Any>, env: String = HUB) =
            frame(JSONObject().put("type", "settings").put("subId", "s").put("settings", JSONObject(mapOf(*values))), env)

        fun projects(vararg projects: JSONObject, env: String = HUB) =
            frame(JSONObject().put("type", "projects").put("subId", "p").put("projects", JSONArray(projects.toList())), env)

        fun fleet(studioOnline: Boolean = true, home: String? = null) = frame(
            JSONObject().put("type", "fleet_summary").put("subId", "f").put("seq", 1).put("alertCount", 0).putOpt("homeNodeId", home).put(
                "machines",
                JSONArray()
                    .put(JSONObject().put("nodeId", HUB).put("name", "Hub Mac").put("state", "online").put("self", true))
                    .put(JSONObject().put("nodeId", STUDIO).put("name", "Studio").put("state", if (studioOnline) "online" else "offline")),
            ),
        )

        suspend fun openStudio() = live.openNewTaskFleetMachine(HUB, STUDIO)

        fun project(environmentId: String = HUB, id: String = "goat"): NewTaskProject =
            live.newTaskCatalog.value.project(NewTaskProjectRef(environmentId, id))!!

        fun open(project: NewTaskProject = project(), draft: String = "r1") = controller.ensureLoaded(draft, project)

        suspend fun send(project: NewTaskProject = project(), draft: String = "r1"): JSONObject {
            store.update(draft) { it.copy(selectedBranch = it.selectedBranch ?: "main", text = "Fix it") }
            val outcome = controller.start(draft, project)
            assertTrue("not started: $outcome", outcome is NewTaskStartOutcome.Started)
            return JSONObject(bridge.sentRpcs.last { it.method == "start_thread" }.paramsJson)
        }

        fun chooser() = projectChooserScope(live.newTaskCatalog.value, GoatRoute.NewTaskProject(defaultMachine = true), null)
    }

    private fun project(id: String = "goat", mode: String? = null, model: String? = null, instance: String = "claude", effort: String? = null, root: String = "/work/$id") = JSONObject()
        .put("id", id).put("title", id).put("workspaceRoot", root)
        .putOpt("defaultThreadEnvMode", mode)
        .put(
            "defaultModelSelection",
            model?.let {
                JSONObject().put("instanceId", instance).put("model", it).apply {
                    if (effort != null) put("options", JSONArray().put(JSONObject().put("id", "reasoningEffort").put("value", effort)))
                }
            } ?: JSONObject.NULL,
        )

    private fun providers() = JSONObject().put("type", "providers").put("subId", "pr").put("providers", providerList())

    private fun providerList() = JSONArray()
        .put(provider("codex", "gpt-6.3-astra", "shared"))
        .put(provider("claude", "opus", "shared"))

    private fun provider(id: String, vararg models: String) = JSONObject().put("instanceId", id).put("driver", id)
        .put("models", JSONArray(models.map { JSONObject().put("slug", it).put("name", it).put("capabilities", JSONObject().put("optionDescriptors", JSONArray().put(effort(id)))) }))

    /** Every host model describes its effort (the goat2-engine-claude and goat2-engine-codex catalogs). One it does not describe is not sent. */
    private fun effort(provider: String) = JSONObject().put("id", if (provider == "claude") "effort" else "reasoningEffort").put("type", "select").put("label", "Reasoning")
        .put("options", JSONArray(listOf("medium", "high").map { JSONObject().put("id", it).put("label", it.replaceFirstChar(Char::uppercase)) }))

    private val studioOptions get() = JSONObject().put(
        "machineNewThreadOptions",
        JSONObject().put("projects", JSONArray().put(project(mode = "worktree", model = "opus")).put(project("plain"))).put("providers", providerList()),
    ).toString()

    private fun JSONObject.strategy() = getJSONObject("workspaceStrategy")

    // ---- ST-01: a start never changes the computer's settings ----

    @Test
    fun st01_startingOnARelayedMachineLeavesTheComputersDefaultMachineAlone() = runBlocking<Unit> {
        val phone = Phone()
        phone.fleet()
        phone.openStudio()
        val there = phone.project(STUDIO)
        phone.open(there)
        val sent = phone.send(there)
        assertEquals(STUDIO, sent.getJSONObject("machine").getString("nodeId"))
        assertEquals("the computer's settings were written", emptyList<String>(), phone.bridge.sentRpcs.filter { it.method == "update_settings" }.map { it.paramsJson })
    }

    @Test
    fun st01_theLastMachineIsKeptOnThePhoneAlsoAfterARestart() = runBlocking<Unit> {
        val phone = Phone()
        phone.fleet()
        phone.projects(project())
        phone.settings("defaultExecutionMachine" to "last")
        assertEquals("nothing was started yet", HUB, phone.chooser().selectedEnvironmentId)
        phone.openStudio()
        val there = phone.project(STUDIO)
        phone.open(there)
        phone.send(there)
        assertEquals(STUDIO, phone.chooser().selectedEnvironmentId)

        val restarted = Phone()
        restarted.fleet()
        restarted.settings("defaultExecutionMachine" to "last")
        assertEquals(STUDIO, restarted.chooser().selectedEnvironmentId)
        restarted.fleet(studioOnline = false)
        assertEquals("an offline last machine gives way to the computer", HUB, restarted.chooser().selectedEnvironmentId)

        restarted.fleet()
        restarted.projects(project())
        restarted.open()
        restarted.send()
        assertEquals("a start on the computer itself is the last one now", HUB, restarted.chooser().selectedEnvironmentId)
    }

    // ---- GP-14: the project's workspace default ----

    @Test
    fun gp14_aProjectSetToNewWorktreeStartsInOne() = runBlocking<Unit> {
        for ((id, type) in listOf("goat" to "worktree", "plain" to "root", "local" to "root")) {
            val phone = Phone()
            phone.projects(project(mode = "worktree"), project("plain"), project("local", mode = "local"))
            val target = phone.project(id = id)
            phone.open(target)
            assertEquals(id, type == "worktree", phone.store.get("r1").workspaceMode == NewTaskWorkspaceMode.WORKTREE)
            assertEquals(id, type, phone.send(target).strategy().getString("type"))
        }
    }

    @Test
    fun gp14_aRelayedMachinesProjectStartsInANewWorktree() = runBlocking<Unit> {
        val phone = Phone()
        phone.fleet()
        phone.openStudio()
        val there = phone.project(STUDIO)
        phone.open(there)
        assertEquals("worktree", phone.send(there).strategy().getString("type"))
    }

    @Test
    fun gp14_thePersonsChoiceWinsAndAnotherProjectBringsItsOwnDefault() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project(mode = "worktree"), project("plain"))
        phone.open()
        phone.controller.setWorkspaceMode("r1", NewTaskWorkspaceMode.LOCAL)
        phone.projects(project(mode = "worktree"), project("plain"))
        phone.open()
        assertEquals("the choice was overwritten", NewTaskWorkspaceMode.LOCAL, phone.store.get("r1").workspaceMode)
        phone.store.resetWorkspace("r1")
        phone.open(phone.project(id = "plain"))
        assertEquals(NewTaskWorkspaceMode.LOCAL, phone.store.get("r1").workspaceMode)
        phone.store.resetWorkspace("r1")
        phone.open()
        assertEquals(NewTaskWorkspaceMode.WORKTREE, phone.store.get("r1").workspaceMode)
    }

    @Test
    fun gp14_aTaskQueuedOfflineKeepsWhatItShowedAlsoAfterAnEdit() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project())
        val client = object : GoatCoreClient by phone.live {
            override val newTaskCatalog = MutableStateFlow(phone.live.newTaskCatalog.value.let { it.copy(environments = it.environments.map { env -> env.copy(phase = NewTaskConnectionPhase.OFFLINE) }) })
        }
        val controller = NewTaskDraftController(client, phone.store, scope)
        controller.ensureLoaded("r1", phone.project())
        controller.setText("r1", "Later")
        assertEquals(NewTaskStartOutcome.Queued, controller.start("r1", phone.project()))
        phone.projects(project(mode = "worktree", model = "opus"))
        client.newTaskCatalog.value = phone.live.newTaskCatalog.value
        controller.consumeStartResult("r1")
        controller.setText("r1", "Later, edited")
        controller.applyDefaults("r1", phone.project())
        controller.loadModels("r1", phone.project().ref).join()
        assertEquals(NewTaskWorkspaceMode.LOCAL, phone.store.get("r1").workspaceMode)
        assertEquals("gpt-6.3-astra", phone.store.get("r1").selection?.modelId)
    }

    @Test
    fun gp14_aDraftWhoseAnswerWasLostStillTakesTheDefaultOfAnotherProject() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project(mode = "worktree"), project("plain"))
        phone.open(phone.project(id = "plain"))
        phone.store.update("r1") { it.copy(sent = NewTaskSentStart(1L, "{}")) }
        phone.store.resetWorkspace("r1")
        phone.open()
        assertEquals(NewTaskWorkspaceMode.WORKTREE, phone.store.get("r1").workspaceMode)
    }

    @Test
    fun gp14_aSavedDraftRemembersWhatThePersonChose() {
        val prefs = context.getSharedPreferences("a1-drafts", Context.MODE_PRIVATE)
        NewTaskFlowStore(SharedPreferencesNewTaskDraftPersistence(prefs)).update("chosen") {
            it.copy(text = "a", workspaceChosen = true, startFromOriginChosen = true, selectionChosen = true)
        }
        // A draft of the version before: Local, and nothing says whether anyone chose it.
        val earlier = JSONObject(prefs.getString("draft:chosen", null)!!).put("requestId", "earlier")
        for (key in listOf("workspaceChosen", "startFromOriginChosen", "selectionChosen")) earlier.remove(key)
        prefs.edit().putString("draft:earlier", earlier.toString()).commit()
        val restarted = NewTaskFlowStore(SharedPreferencesNewTaskDraftPersistence(prefs))
        val phone = Phone()
        phone.projects(project(mode = "worktree"))
        val controller = NewTaskDraftController(phone.live, restarted, scope)
        listOf("chosen", "earlier").forEach { controller.applyDefaults(it, phone.project()) }
        assertEquals(NewTaskWorkspaceMode.LOCAL, restarted.get("chosen").workspaceMode)
        assertFalse(restarted.get("chosen").startFromOrigin)
        assertEquals(NewTaskWorkspaceMode.WORKTREE, restarted.get("earlier").workspaceMode)
    }

    // ---- AS-02: "Use last project" ----

    @Test
    fun as02_theSwitchDecidesWhereNewThreadOpens() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project(), project("other"))
        phone.live.rememberNewTaskProject(NewTaskProjectRef(HUB, "other"))
        fun entry(client: LiveGoatCoreClient = phone.live) = resolveNewTaskEntry(client.newTaskCatalog.value, "r1")
        assertEquals("other", (entry() as NewTaskEntry.Draft).draft.projectId)

        phone.live.settingsSuite.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        assertEquals(NewTaskEntry.ChooseProject, entry())

        phone.live.settingsSuite.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, true))
        assertEquals("other", (entry() as NewTaskEntry.Draft).draft.projectId)
    }

    @Test
    fun as02_theSwitchReachesACatalogAScreenIsReadingAndHoldsAfterARestart() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project())
        val seen = mutableListOf<Boolean>()
        val watching = CoroutineScope(SupervisorJob() + mainDispatcher)
        watching.launch { phone.live.newTaskCatalog.collect { seen += it.useLastProject } }
        phone.live.settingsSuite.apply(SettingsMutation.Toggle(SettingsControlIds.THREAD_USE_LAST_PROJECT, false))
        assertEquals(listOf(true, false), seen.distinct())
        watching.cancel()

        // The next launch: Settings was not opened, only the app's own draft runtime exists.
        LiveSettingsSuiteRuntimeBindings.appContext = null
        NewTaskRuntime(context, scope)
        val restarted = Phone()
        restarted.projects(project())
        restarted.live.rememberNewTaskProject(NewTaskProjectRef(HUB, "goat"))
        assertEquals(NewTaskEntry.ChooseProject, resolveNewTaskEntry(restarted.live.newTaskCatalog.value, "r1"))
    }

    @Test
    fun as02_theLastProjectOpensAgainAfterARestart() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project(), project("other"))
        phone.live.rememberNewTaskProject(NewTaskProjectRef(HUB, "other"))
        val restarted = Phone()
        restarted.projects(project(), project("other"))
        assertEquals("other", (resolveNewTaskEntry(restarted.live.newTaskCatalog.value, "r1") as NewTaskEntry.Draft).draft.projectId)
    }

    // ---- ST-02: the computer's "Default machine" ----

    @Test
    fun st02_newThreadOpensOnTheDefaultMachine() = runBlocking<Unit> {
        val phone = Phone()
        phone.fleet()
        phone.projects(project())
        phone.settings("defaultExecutionMachine" to STUDIO)
        assertEquals(STUDIO, phone.chooser().selectedEnvironmentId)
        assertEquals(STUDIO, phone.chooser().startTarget?.environmentId)
        phone.settings("defaultExecutionMachine" to HUB)
        assertEquals(HUB, phone.chooser().selectedEnvironmentId)
    }

    @Test
    fun st02_hubIsTheFleetsHomeMachine() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project())
        phone.settings("defaultExecutionMachine" to "hub")
        phone.fleet(home = STUDIO)
        assertEquals(STUDIO, phone.chooser().selectedEnvironmentId)
        phone.frame(JSONObject().put("type", "fleet_delta").put("subId", "f").put("seq", 2).put("homeNodeId", HUB))
        assertEquals("the Home machine moved", HUB, phone.chooser().selectedEnvironmentId)
        phone.frame(JSONObject().put("type", "fleet_delta").put("subId", "f").put("seq", 3).put("homeNodeId", STUDIO))
        assertEquals(STUDIO, phone.chooser().selectedEnvironmentId)
        phone.frame(JSONObject().put("type", "fleet_delta").put("subId", "f").put("seq", 4).put("homeNodeId", JSONObject.NULL))
        assertEquals("no Home machine is the computer itself", HUB, phone.chooser().selectedEnvironmentId)
    }

    @Test
    fun st02_anEmptyCatalogStartsNoProjectOnTheDefaultMachine() = runBlocking<Unit> {
        val phone = Phone()
        phone.connect(BOX, "Linux box")
        phone.projects()
        phone.projects(env = BOX)
        phone.live.switchActiveHost(HUB)
        phone.settings("defaultExecutionMachine" to BOX)
        assertEquals(BOX, (resolveNewTaskEntry(phone.live.newTaskCatalog.value, "r1") as NewTaskEntry.Draft).draft.environmentId)
        phone.settings("defaultExecutionMachine" to "last")
        assertEquals(
            "with Last used, the machine the list shows wins",
            BOX,
            (resolveNewTaskEntry(phone.live.newTaskCatalog.value, "r1", listEnvironmentId = BOX) as NewTaskEntry.Draft).draft.environmentId,
        )
    }

    @Test
    fun st02_theLastProjectMovesToTheChosenMachineWhenItHasACopy() = runBlocking<Unit> {
        val phone = Phone()
        phone.connect(BOX, "Linux box")
        phone.live.switchActiveHost(HUB)
        phone.projects(project(), project("only-here"))
        phone.projects(project("first-on-box"), project("goat-on-box", root = "/srv/goat"), env = BOX)
        fun entry(last: String): NewTaskEntry.Draft {
            runBlocking { phone.live.rememberNewTaskProject(NewTaskProjectRef(HUB, last)) }
            return resolveNewTaskEntry(phone.live.newTaskCatalog.value, "r1") as NewTaskEntry.Draft
        }
        phone.settings("defaultExecutionMachine" to "last")
        assertEquals("Last used moves no project", HUB to "goat", entry("goat").draft.let { it.environmentId to it.projectId })
        phone.settings("defaultExecutionMachine" to BOX)
        assertEquals(BOX to "goat-on-box", entry("goat").draft.let { it.environmentId to it.projectId })
        assertEquals("never another project", BOX to NO_PROJECT_START_LOCATION_ID, entry("only-here").draft.let { it.environmentId to it.projectId })
    }

    @Test
    fun st02_aProjectWaitsForItsRelayedDefaultMachineAndOpensThere() = runBlocking<Unit> {
        val phone = phoneWithStudioAsDefault()
        phone.live.rememberNewTaskProject(NewTaskProjectRef(HUB, "goat"))
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.NewTaskProject) {} })
        assertTrue(navigator.startNewTask(phone.live.newTaskCatalog.value, requestId = "r1"))
        val opened = Chooser(phone, navigator.topRoute as GoatRoute.NewTaskProject).opened
        assertEquals(listOf(STUDIO to "goat"), opened.map { it.environmentId to it.id })
        assertEquals("already open: straight to the draft", STUDIO, (resolveNewTaskEntry(phone.live.newTaskCatalog.value, "r2") as NewTaskEntry.Draft).draft.environmentId)

        val offline = phoneWithStudioAsDefault(online = false)
        offline.live.rememberNewTaskProject(NewTaskProjectRef(HUB, "goat"))
        val entry = resolveNewTaskEntry(offline.live.newTaskCatalog.value, "r3") as NewTaskEntry.OpenDefaultMachine
        val chooser = Chooser(offline, defaultMachineRoute(entry.suggested))
        assertTrue("nothing opens on another machine by itself", chooser.opened.isEmpty() && chooser.view is DefaultMachineView.Notice)
    }

    @Test
    fun st02_aPairedDefaultMachineThatStillSendsItsProjectsIsWaitedFor() = runBlocking<Unit> {
        val phone = Phone()
        phone.connect(BOX, "Linux box")
        phone.live.switchActiveHost(HUB)
        phone.projects(project())
        phone.live.rememberNewTaskProject(NewTaskProjectRef(HUB, "goat"))
        phone.settings("defaultExecutionMachine" to BOX)
        val entry = resolveNewTaskEntry(phone.live.newTaskCatalog.value, "r1") as NewTaskEntry.OpenDefaultMachine
        val chooser = Chooser(phone, defaultMachineRoute(entry.suggested))
        assertTrue("opened before its projects are known", chooser.opened.isEmpty())
        phone.projects(project("goat-on-box", root = "/srv/goat"), env = BOX)
        chooser.settle()
        assertEquals(listOf(BOX to "goat-on-box"), chooser.opened.map { it.environmentId to it.id })
    }

    // ---- NQ-02: "Start from remote" ----

    @Test
    fun nq02_aNewWorktreeFollowsTheComputersSetting() = runBlocking<Unit> {
        for (fromRemote in listOf(true, false)) {
            val phone = Phone()
            phone.projects(project(mode = "worktree"))
            phone.settings("newWorktreesStartFromOrigin" to fromRemote)
            phone.open()
            assertEquals(fromRemote, phone.store.get("r1").startFromOrigin)
            assertEquals(fromRemote, phone.send().strategy().getBoolean("startFromOrigin"))
        }
    }

    @Test
    fun nq02_aWorktreeThePersonPicksFollowsItTooAndTheirToggleStays() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project())
        phone.settings("newWorktreesStartFromOrigin" to true)
        phone.open()
        phone.controller.setWorkspaceMode("r1", NewTaskWorkspaceMode.WORKTREE)
        assertTrue(phone.store.get("r1").startFromOrigin)
        phone.controller.setStartFromOrigin("r1", false)
        phone.open()
        assertFalse("the person's toggle was overwritten", phone.send().strategy().getBoolean("startFromOrigin"))
    }

    @Test
    fun nq02_aRelayedMachineFollowsTheComputerThatRelaysIt() = runBlocking<Unit> {
        val phone = Phone()
        phone.fleet()
        phone.settings("newWorktreesStartFromOrigin" to false)
        phone.openStudio()
        val there = phone.project(STUDIO)
        phone.open(there)
        assertFalse(phone.send(there).strategy().getBoolean("startFromOrigin"))
    }

    // ---- GP-15: the project's model ----

    @Test
    fun gp15_aNewTaskStartsOnTheProjectsModel() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project(model = "shared", instance = "claude", effort = "high"))
        phone.open()
        val model = phone.send().getJSONObject("modelSelection")
        assertEquals("shared", model.getString("model"))
        assertEquals("the same model name exists under another provider", "claude", model.getString("instanceId"))
        assertEquals("high", model.getJSONArray("options").getJSONObject(0).getString("value"))
        for (id in listOf("plain", "gone")) {
            val other = Phone()
            other.projects(project("plain"), project("gone", model = "removed"))
            other.open(other.project(id = id))
            assertEquals(id, "gpt-6.3-astra", other.send(other.project(id = id)).getJSONObject("modelSelection").getString("model"))
        }
    }

    @Test
    fun gp15_aChosenModelStaysAndAnUntouchedOneFollowsTheProject() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(project(model = "opus"), project("plain"))
        phone.open(phone.project(id = "plain"))
        assertEquals("gpt-6.3-astra", phone.store.get("r1").selection?.modelId)
        phone.store.resetWorkspace("r1")
        phone.open()
        assertEquals("opus", phone.store.get("r1").selection?.modelId)
        phone.controller.setSelection("r1", phone.store.get("r1").selection!!.copy(runtimeMode = "Supervised"))
        assertFalse("a runtime mode is not a choice of model", phone.store.get("r1").selectionChosen)
        val picked = phone.store.get("r1").availableModels.first { it.id == "shared" }
        phone.controller.setSelection("r1", phone.store.get("r1").selection!!.copy(modelId = picked.id, modelLabel = picked.label, providerInstanceId = picked.providerInstanceId))
        phone.store.resetWorkspace("r1")
        phone.open()
        assertEquals("shared", phone.store.get("r1").selection?.modelId)
    }

    // ---- Choose project opens a relayed default machine first ----

    private object NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }

    /** What the chooser reads, composed without a window: a mounted screen would need a JVM of its own. */
    private inner class Chooser(phone: Phone, route: GoatRoute.NewTaskProject = GoatRoute.NewTaskProject(defaultMachine = true)) {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.coroutineContext + clock)
        var view: DefaultMachineView? = null
        val opened = mutableListOf<NewTaskProject>()
        private var catalog = NewTaskCatalog.NotAttached
        val startsOn: String? get() = projectChooserScope(catalog, GoatRoute.NewTaskProject(defaultMachine = true), null).startTarget?.environmentId

        init {
            scope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            Composition(NoNodes, recomposer).setContent {
                val live by phone.live.newTaskCatalog.collectAsState()
                val shown = rememberDefaultMachineView(true, live, phone.live)
                view = shown
                catalog = shown.applyTo(live)
                OpenSuggestedProject(route, shown, phone.live) { opened += it }
            }
            settle()
        }

        fun settle() = repeat(5) {
            Snapshot.sendApplyNotifications()
            clock.sendFrame(0L)
        }
    }

    private fun Phone.opened() = bridge.sentRpcs.count { it.method == "get_machine_new_thread_options" }

    private fun phoneWithStudioAsDefault(online: Boolean = true) = Phone().apply {
        fleet(studioOnline = online)
        projects(this@Beta24NewTaskDefaultMachineTest.project())
        settings("defaultExecutionMachine" to STUDIO)
    }

    @Test
    fun st02_theChooserOpensARelayedDefaultMachineAndStartsThere() {
        val phone = phoneWithStudioAsDefault()
        val chooser = Chooser(phone)
        assertEquals(1, phone.opened())
        assertEquals(DefaultMachineView.Ready, chooser.view)
        assertEquals(STUDIO, chooser.startsOn)
        assertTrue("its projects are listed", phone.live.newTaskCatalog.value.projects.any { it.environmentId == STUDIO })
    }

    @Test
    fun st02_anOfflineDefaultMachineIsNamedAndNotOpened() {
        val phone = phoneWithStudioAsDefault(online = false)
        val chooser = Chooser(phone)
        assertEquals("Your default machine Studio is not available", (chooser.view as DefaultMachineView.Notice).title)
        assertEquals("the rows then name the computer", HUB, chooser.startsOn)
        assertEquals(0, phone.opened())
        phone.fleet()
        chooser.settle()
        assertEquals("it came back", STUDIO, chooser.startsOn)
    }

    @Test
    fun st02_aDefaultMachineThatDoesNotOpenCanBeTriedAgain() {
        val phone = phoneWithStudioAsDefault().apply { studioOpens = false }
        val chooser = Chooser(phone)
        val notice = chooser.view as DefaultMachineView.Notice
        assertEquals("Could not open Studio", notice.title)
        assertEquals(HUB, chooser.startsOn)
        phone.studioOpens = true
        notice.onRetry!!.invoke()
        chooser.settle()
        assertEquals(2, phone.opened())
        assertEquals(DefaultMachineView.Ready, chooser.view)
        assertEquals(STUDIO, chooser.startsOn)
    }

    private companion object {
        const val HUB = "env-hub-1"
        const val STUDIO = "studio-node"
        const val BOX = "env-box-1"
    }
}
