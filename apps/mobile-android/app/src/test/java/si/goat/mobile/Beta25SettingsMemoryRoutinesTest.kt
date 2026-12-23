package si.goat.mobile

import android.content.Context
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import java.time.Instant
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CloudHttpResponse
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.MobileOAuthContract
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.*
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.*
import si.goat.mobile.features.settings.account.webSessionControls
import si.goat.mobile.features.settings.archive.ArchivedThreadSwipeAction
import si.goat.mobile.features.settings.archive.archivedThreadSwipeAction
import si.goat.mobile.features.settings.memory.*
import si.goat.mobile.features.settings.pages.*
import si.goat.mobile.features.settings.projectoverview.*
import si.goat.mobile.features.settings.scheduledtasks.*
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** Beta .25 lane A5: settings, memory and routines (parity D3, D4, D5 and D6 findings). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta25SettingsMemoryRoutinesTest {

    private val app = ApplicationProvider.getApplicationContext<Context>()

    @Before
    fun setUp() {
        SettingsLiveSubscriptionStore.resetForTesting()
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        app.getSharedPreferences("goat2_settings_local_prefs", Context.MODE_PRIVATE).edit().clear().commit()
    }

    @After
    fun tearDown() {
        SettingsLiveSubscriptionStore.resetForTesting()
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
        runCatching { Dispatchers.resetMain() }
    }

    // ---- D3-NEW-02: the same file name on two computers ----

    @Test
    fun removingUserMdOnOneComputerNeverTouchesTheOther() = runTest {
        val phone = Phone(this, STUDIO, MINI)
        phone.http = { _, _, _ -> 404 to "{}" }
        phone.bridge.rpcResponder = { rpc ->
            true to when (rpc.method) {
                "memory_list_files" -> """{"memoryFiles":[{"path":"USER.md","title":"USER.md","kind":"l1"}]}"""
                "memory_read_file" -> """{"memoryFile":{"path":"USER.md","content":"text on ${rpc.environmentId}","revision":"r-${rpc.environmentId}"}}"""
                else -> "{}"
            }
        }
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val viewModel = SettingsSuiteViewModel(phone.service)
        viewModel.load()
        runCurrent()
        for (computer in listOf(MINI, STUDIO)) {
            // Both computers hold the file each time, so whichever one comes first in the list, one of the two rounds shows a mix-up.
            for (holder in listOf(STUDIO, MINI)) {
                viewModel.loadMemoryFiles(holder)
                runCurrent()
            }
            assertEquals(2, viewModel.uiState.value.visibleSnapshot!!.memory.count { it.path == "USER.md" })
            phone.bridge.sentRpcs.clear()
            viewModel.selectMemoryV2Environment(computer)
            val forget = SettingsConfirmation.ForgetMemory("USER.md", environmentId = computer)
            viewModel.request(forget)
            viewModel.confirm(forget)
            runCurrent()
            val removed = phone.bridge.sentRpcs.filter { it.method == "memory_remove_file" }
            assertEquals("Only the chosen computer loses its file", listOf(computer), removed.map { it.environmentId })
            assertEquals("r-$computer", JSONObject(removed.single().paramsJson).getString("baseRevision"))
            val undo = viewModel.uiState.value.memoryUndo
            assertEquals("The undo belongs to that computer, so its page shows it", computer, undo?.environmentId)
            assertEquals("text on $computer", undo?.content)
        }
    }

    @Test
    fun aRemovalThatNamesNoComputerIsRefusedWhenTwoHoldTheFile() = runTest {
        val item = { env: String -> SettingsMemoryItem("USER.md", "USER.md", "l1", environmentId = env, path = "USER.md") }
        val snapshot = previewSnapshot().copy(memory = listOf(item(STUDIO), item(MINI)))
        val asked = mutableListOf<String>()
        val service = object : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
            override suspend fun removeMemoryWithUndo(environmentId: String, memoryId: String) =
                M4CResult.Success(snapshot to MemoryRemovedBackup(memoryId, environmentId, memoryId, "", "", "")).also { asked += environmentId }
        }
        val next = MemoryUndoRunner.forgetWithUndo(service, SettingsSuiteUiState(loadState = SettingsSuiteLoadState.Loaded(snapshot)), "USER.md")
        assertEquals(emptyList<String>(), asked)
        assertNotNull(next.actionErrorMessage)
        assertNull(next.memoryUndo)
    }

    // ---- N-04, N-10, D4-NEW-14, D4-NEW-15, DM-03, D5 row 7: routines ----

    @Test
    fun routineFramesCarryOnlyWhatTheComputerAccepts() = runTest {
        val phone = Phone(this, STUDIO)
        phone.bridge.rpcResponder = { _ -> true to """{"scheduledTask":{"scheduledTaskId":"st-1","title":"Check"}}""" }
        for (strategy in listOf(
            ScheduledTaskWorkspaceStrategy.Root,
            ScheduledTaskWorkspaceStrategy.Worktree("release", startFromOrigin = false),
            ScheduledTaskWorkspaceStrategy.ExistingWorktree("/srv/checkout"),
        )) {
            for (id in listOf(null, "st-1")) {
                phone.bridge.sentRpcs.clear()
                assertTrue(phone.service.upsertScheduledTask(STUDIO, request(id, workspace = strategy)) is M4CResult.Success)
                val sent = phone.bridge.sentRpcs.single { it.method.endsWith("_scheduled_task") }
                val accepted = if (id == null) CREATE_TASK_KEYS else UPDATE_TASK_KEYS
                // closed_frames.rs refuses the whole save for one unknown key.
                assertEquals(emptySet<String>(), JSONObject(sent.paramsJson).keys().asSequence().toSet() - accepted)
            }
        }
    }

    @Test
    fun oneConversationWithoutAThreadIsNotSavedAsANewThreadEachRun() = runTest {
        val phone = Phone(this, STUDIO)
        phone.bridge.rpcResponder = { _ -> true to """{"scheduledTask":{"scheduledTaskId":"st-1","title":"Check"}}""" }
        val refused = phone.service.upsertScheduledTask(STUDIO, request(null, threadMode = ScheduledTaskThreadMode.CONTINUE))
        assertTrue("The computer would start a new thread on every run", refused is M4CResult.Failure)
        assertTrue(phone.bridge.sentRpcs.none { it.method == "create_scheduled_task" })

        phone.service.upsertScheduledTask(STUDIO, request(null, threadMode = ScheduledTaskThreadMode.CONTINUE, threadId = "thr-9"))
        val bound = JSONObject(phone.bridge.sentRpcs.single { it.method == "create_scheduled_task" }.paramsJson)
        assertEquals("thr-9", bound.getString("boundThreadId"))
        assertFalse(bound.getBoolean("freshSession"))
    }

    @Test
    fun aTimeWithoutAZoneIsNotLabelledWithThePhonesZone() = runTest {
        val phone = Phone(this, STUDIO)
        phone.bridge.rpcResponder = { rpc -> true to if (rpc.method == "list_scheduled_tasks") """{"scheduledTasks":[]}""" else "{}" }
        assertNull(phone.catalog().environments.single().timeZone)
        phone.bridge.rpcResponder = { rpc ->
            true to if (rpc.method == "list_scheduled_tasks") """{"scheduledTasks":[],"timeZone":"Asia/Seoul"}""" else "{}"
        }
        assertEquals("Asia/Seoul", phone.catalog().environments.single().timeZone)
    }

    @Test
    fun theThreadModeOfASavedRoutineIsReadSoImportantUpdatesIsOffered() = runTest {
        val phone = Phone(this, STUDIO)
        phone.tasks(
            task("bound", """"boundThreadId":"thr-1","freshSession":false"""),
            task("fresh", """"boundThreadId":"thr-2","freshSession":true"""),
            task("loose", """"boundThreadId":null,"freshSession":false"""),
        )
        val tasks = phone.catalog().tasks.associateBy { it.id }
        assertEquals(ScheduledTaskThreadMode.CONTINUE, tasks.getValue("bound").threadMode)
        assertEquals(ScheduledTaskThreadMode.FRESH_SESSION, tasks.getValue("fresh").threadMode)
        assertEquals(ScheduledTaskThreadMode.NEW_THREAD, tasks.getValue("loose").threadMode)
        assertNull("A null thread is no thread", tasks.getValue("loose").threadId)
        assertTrue(offersImportantUpdates(editScheduledTaskDraft(tasks.getValue("bound"))))
        assertTrue(offersImportantUpdates(editScheduledTaskDraft(tasks.getValue("fresh"))))
        assertFalse(offersImportantUpdates(editScheduledTaskDraft(tasks.getValue("loose"))))
    }

    @Test
    fun aSignedWebhookRotatesItsSecretWithoutItsAddress() = runTest {
        val phone = Phone(this, STUDIO)
        phone.emit(STUDIO, """{"type":"host_status","contractsVersion":1,"mobileRoutineCrud":true}""")
        runCurrent()
        phone.tasks(
            """{"scheduledTaskId":"hook","title":"Hook","prompt":"p","enabled":true,"webhookUrl":null,
               "schedule":{"type":"webhook","signature":{"header":"X-Sig","secretSet":true}}}""",
            """{"scheduledTaskId":"plain","title":"Plain","prompt":"p","enabled":true,"schedule":{"type":"webhook"}}""",
        )
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val editor = SettingsScheduledTaskEditorViewModel(phone.service)
        editor.openEdit("hook", STUDIO)
        runCurrent()
        assertTrue("The computer no longer sends the address to a phone (#7046)", editor.uiState.value.canRotateWebhook)
        editor.openEdit("plain", STUDIO)
        runCurrent()
        assertFalse("An unsigned webhook has no secret to rotate", editor.uiState.value.canRotateWebhook)
    }

    // ---- D3-NEW-08..12: account, machines and archive ----

    @Test
    fun revokingAComputerAlsoRevokesWhatItAdmitted() = runTest {
        val phone = Phone(this, STUDIO)
        phone.http = { _, _, _ -> 200 to "{}" }
        phone.emit(STUDIO, fleet("mini-node", "Mini"))
        runCurrent()
        phone.service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.RevokeDevice("mini-node", "Mini")))
        phone.service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.RevokeDevice("phone-7", "Old phone")))
        val bodies = phone.posts.filter { it.first == "/api/account/devices/revoke" }.map { JSONObject(it.second) }
        assertEquals("mini-node", bodies[0].getString("nodeId"))
        assertTrue(bodies[0].getBoolean("compromised"))
        assertEquals("phone-7", bodies[1].getString("phoneId"))
        assertFalse("A phone admits nobody", bodies[1].has("compromised"))
    }

    @Test
    fun removingTheOnlyComputerClearsWhatTheNextLaunchShows() = runTest {
        val phone = Phone(this, STUDIO)
        val coordinator = (app as GoatNativeApplication).hotShellCoordinator
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        coordinator.attachLiveClient(phone.client, backgroundScope, dispatcher)
        testScheduler.advanceTimeBy(5_000L)
        runCurrent()
        val store = si.goat.mobile.core.persistence.HotShellDiskSnapshotStore.forContext(app)
        assertNotNull("The launch list was saved", store.loadSync())
        phone.disconnect(STUDIO) // Only a connected workspace is saved again, so an offline computer stayed in the saved list.
        assertEquals(CoreActionResult.Accepted, phone.client.removeHost(STUDIO))
        testScheduler.advanceTimeBy(5_000L)
        runCurrent()
        assertNull("A removed computer must not come back at the next launch", store.loadSync())
    }

    @Test
    fun unarchiveGoesToTheComputerOfTheThread() = runTest {
        val phone = Phone(this, STUDIO, MINI)
        phone.bridge.sentRpcs.clear()
        for (computer in listOf(MINI, STUDIO)) {
            phone.service.apply(SettingsMutation.Act(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX + "$computer::thr-1"))
        }
        val sent = phone.bridge.sentRpcs.filter { it.method == "archive_thread" }
        assertEquals(listOf(MINI, STUDIO), sent.map { it.environmentId })
        assertEquals(listOf("thr-1", "thr-1"), sent.map { JSONObject(it.paramsJson).getString("threadId") })
    }

    // ---- AS-10, AS-11, BO-09, ST-06, TH-02 ----

    @Test
    fun aFailedWebSessionLoadIsNotAnEmptyList() = runTest {
        val phone = Phone(this, STUDIO)
        phone.http = { _, path, _ -> if (path.endsWith("web-sessions")) 500 to "{}" else 200 to """{"status":"signed_in"}""" }
        val failed = (phone.service.loadSnapshot() as M4CResult.Success).value
        assertNotNull(failed.webSessionsError)
        assertTrue(webSessionControls(failed).none { it.id == "account.webSessions.empty" })
        phone.http = { _, path, _ -> 200 to if (path.endsWith("web-sessions")) """{"sessions":[]}""" else """{"status":"signed_in"}""" }
        val loaded = (phone.service.loadSnapshot() as M4CResult.Success).value
        assertNull(loaded.webSessionsError)
        assertTrue(webSessionControls(loaded).any { it.id == "account.webSessions.empty" })
    }

    @Test
    fun theComputerUseStepCompletesWhenTheComputerIsReady() = runTest {
        suspend fun signal(state: String): SettingsEnvironment? {
            val phone = Phone(this, STUDIO)
            phone.bridge.rpcResponder = { rpc ->
                true to if (rpc.method == "computer_use_permissions") {
                    """{"computerUsePermissions":{"platform":"macos","enabled":true,"state":"$state"}}"""
                } else {
                    "{}"
                }
            }
            phone.service.loadSnapshot()
            val shown = SettingsChecklist.computerUseSignal((phone.service.loadSnapshot() as M4CResult.Success).value)
            assertEquals("Not asked again for every switch", 1, phone.bridge.sentRpcs.count { it.method == "computer_use_permissions" })
            return shown
        }
        val missing = signal("permission_missing")
        assertEquals("macos", missing?.platform)
        assertFalse(SettingsChecklist.computerUseCompleted(missing))
        assertTrue(SettingsChecklist.computerUseCompleted(signal("ready")))
        assertFalse("Off or stopped is not set up", SettingsChecklist.computerUseCompleted(signal("driver_unavailable")))
    }

    @Test
    fun theMicrophonePageSaysUnavailableOnlyWithoutAMicrophone() = runTest {
        val phone = Phone(this, STUDIO)
        fun notices(): Int {
            val page = microphone(phone.service.localSnapshot())
            return page.sections.flatMap { it.controls }.count { it.id == "microphone.available" }
        }
        val packages = shadowOf(app.packageManager)
        packages.setSystemFeature(android.content.pm.PackageManager.FEATURE_MICROPHONE, true)
        assertEquals(0, notices())
        packages.setSystemFeature(android.content.pm.PackageManager.FEATURE_MICROPHONE, false)
        assertEquals(1, notices())
    }

    @Test
    fun theKeyboardPageIsReachableAndTheWorkingFooterPromisesNoMoves() {
        val visibility = SettingsSurface.resolve(emptyList(), SettingsScope())
        val rows = SettingsHub.build(visibility, SettingsHubInputs()).flatMap { it.rows }
        assertEquals(SettingsRoute.KEYBOARD, rows.singleOrNull { it.id == "SettingsKeyboard" }?.route)
        assertTrue(keyboard(previewSnapshot()).sections.flatMap { it.controls }.any { it.id == SettingsControlIds.KEYBOARD_RETURN_KEY })

        val footer = threads(previewSnapshot()).sections.single { section -> section.controls.any { it.id == SettingsControlIds.THREAD_WORKING_SECTION } }.footer
        assertFalse(footer.orEmpty().contains("moved"))
        assertNotNull("The footer is translated", SettingsTextCatalog.exact(footer.orEmpty()))
    }

    // ---- DM-03, N-10: the last run and the thread mode of a saved routine ----

    @Test
    fun theLastRunOpensItsThreadOnTheRoutinesComputer() = runTest {
        val phone = Phone(this, STUDIO)
        phone.tasks(
            task("ran", """"lastRunStatus":"succeeded","lastRun":{"firingId":"f","threadId":"thr-run","status":"succeeded"}"""),
            task("queued", """"lastRun":{"firingId":"f","threadId":null,"status":"queued"}"""),
        )
        val tasks = phone.catalog().tasks.associateBy { it.id }
        assertEquals("thr-run", tasks.getValue("ran").lastRunThreadId)
        assertNull(tasks.getValue("queued").lastRunThreadId)
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(STUDIO, "thr-run"))),
            routeFor(SettingsTarget.Thread(STUDIO, "thr-run")),
        )
    }

    @Test
    fun theEditorOffersOnlyThreadModesTheComputerKeepsAndSavesAChange() = runTest {
        val phone = Phone(this, STUDIO)
        phone.emit(STUDIO, """{"type":"host_status","contractsVersion":1,"mobileRoutineCrud":true}""")
        runCurrent()
        phone.tasks(task("bound", """"boundThreadId":"thr-1","freshSession":false"""), task("loose", """"boundThreadId":null,"freshSession":false"""))
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val editor = SettingsScheduledTaskEditorViewModel(phone.service)
        editor.openEdit("loose", STUDIO)
        runCurrent()
        assertEquals(listOf(ScheduledTaskThreadMode.NEW_THREAD, ScheduledTaskThreadMode.FRESH_SESSION), editor.uiState.value.fixedThreadModes)
        editor.openEdit("bound", STUDIO)
        runCurrent()
        assertEquals(listOf(ScheduledTaskThreadMode.CONTINUE, ScheduledTaskThreadMode.FRESH_SESSION), editor.uiState.value.fixedThreadModes)
        editor.updateDraft { withThreadMode(it, ScheduledTaskThreadMode.FRESH_SESSION) }
        assertTrue(editor.uiState.value.hasChanges)

        val change = request("bound", threadMode = ScheduledTaskThreadMode.FRESH_SESSION).delta(phone.catalog().tasks.first { it.id == "bound" })
        assertEquals(true, change.freshSession)
        phone.service.updateScheduledTask(STUDIO, "bound", SettingsTaskPatch(freshSession = true))
        val sent = JSONObject(phone.bridge.sentRpcs.last { it.method == "update_scheduled_task" }.paramsJson)
        assertEquals(setOf("scheduledTaskId", "freshSession"), sent.keys().asSequence().toSet())
        assertTrue(sent.getBoolean("freshSession"))
    }

    // ---- D3-NEW-09: signing out ----

    @Test
    fun signingOutRemovesOnlyTheComputersTheAccountAdded() = runTest {
        val phone = Phone(this, STUDIO)
        phone.signIn("node-$STUDIO", "node-cloud", "node-both")
        for (node in listOf("node-cloud", "node-both", "node-$STUDIO")) phone.client.cloudAuthController.connectAccountMachine(node)
        runCurrent()
        val before = phone.saved()
        assertEquals(setOf(STUDIO, "env-node-cloud", "env-node-both"), before)
        // The person pairs one of them again by QR code: from then on it is theirs, not the account's.
        phone.pairing.upsertCloudAdmittedHost("env-node-both", "node-both", "Both", "pub", "d", listOf("wss://relay.example"), emptyList())

        assertEquals(CoreActionResult.Accepted, phone.client.cloudAuthController.signOutAccount())
        runCurrent()
        assertEquals(setOf(STUDIO, "env-node-both"), phone.saved())
        assertEquals("A second sign-out has nothing left to remove", CoreActionResult.Accepted, phone.client.cloudAuthController.signOutAccount())
        assertEquals(setOf(STUDIO, "env-node-both"), phone.saved())
    }

    // ---- D3-NEW-12: archived threads behind another computer ----

    @Test
    fun relayedArchivedThreadsHaveActionsWhenTheComputerInBetweenAllowsThem() {
        fun thread(remote: Boolean, allowed: Boolean, operate: Boolean = true) =
            SettingsArchivedThread("a::t", "T", "Mini", 0L, environmentId = "a", canOperate = operate, isRemoteMachine = remote, remoteDeleteArchive = allowed)
        assertTrue(thread(remote = false, allowed = false).isOperable)
        assertTrue(thread(remote = true, allowed = true).isOperable)
        assertFalse(thread(remote = true, allowed = false).isOperable)
        assertFalse(thread(remote = true, allowed = true, operate = false).isOperable)
        val swipe = SwipeToDismissBoxValue.StartToEnd
        assertEquals(ArchivedThreadSwipeAction.UNARCHIVE, archivedThreadSwipeAction(swipe, true, true, remoteDeleteArchive = true))
        assertNull(archivedThreadSwipeAction(swipe, true, true, remoteDeleteArchive = false))
    }

    // ---- D3-NEW-13, DM-02, DM-07: memory files ----

    private class MemoryHost(val phone: Phone, var text: String, var revision: String = "r1") {
        val writes get() = phone.bridge.sentRpcs.filter { it.method == "memory_write_file" }.map { JSONObject(it.paramsJson) }

        /** Answers like the computer: the revision has to match and a big cut needs allowShrink. */
        init {
            phone.http = { _, _, _ -> 404 to "{}" }
            phone.bridge.rpcResponder = { rpc ->
                val params = JSONObject(rpc.paramsJson)
                when (rpc.method) {
                    "memory_list_files" -> true to """{"memoryFiles":[{"path":"notes.md","title":"notes.md","kind":"concept"}]}"""
                    "memory_read_file" -> (revision.isNotEmpty()) to
                        JSONObject().put("memoryFile", JSONObject().put("path", "notes.md").put("content", text).put("revision", revision)).toString()
                    "memory_write_file" -> {
                        val fits = params.optString("baseRevision") == revision
                        if (fits) {
                            text = params.getString("content")
                            revision = "r" + (revision.removePrefix("r").ifEmpty { "0" }.toInt() + 1)
                        }
                        fits to """{"memoryEdit":{"revision":"$revision"}}"""
                    }
                    else -> true to "{}"
                }
            }
        }
    }

    private fun TestScope.memoryViewModel(phone: Phone): SettingsSuiteViewModel {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        return SettingsSuiteViewModel(phone.service).also {
            it.load()
            runCurrent()
        }
    }

    @Test
    fun aLargeCutIsAskedAboutAndSavedOnceConfirmed() = runTest {
        val phone = Phone(this, STUDIO)
        val host = MemoryHost(phone, "x".repeat(5_000))
        val viewModel = memoryViewModel(phone)
        viewModel.openMemoryV2Editor(STUDIO, "notes.md")
        runCurrent()
        viewModel.updateMemoryV2DraftContent("short")
        viewModel.saveMemoryV2Draft()
        runCurrent()
        assertEquals("Nothing is sent before the answer", 0, host.writes.size)
        assertTrue(viewModel.uiState.value.memoryV2Editor!!.confirmsShrink)
        viewModel.dismissMemoryShrink()
        assertFalse(viewModel.uiState.value.memoryV2Editor!!.confirmsShrink)
        assertEquals("Keep editing keeps the text", "short", viewModel.uiState.value.memoryV2Editor!!.content)
        viewModel.saveMemoryV2Draft(allowShrink = true)
        runCurrent()
        assertTrue(host.writes.single().getBoolean("allowShrink"))
        assertEquals("short", host.text)
        assertFalse(viewModel.uiState.value.memoryV2Editor!!.dirty)

        assertTrue(MemoryShrinkRule.needsConfirmation("x".repeat(4_097), "y".repeat(2_000)))
        assertFalse("Small files may shrink freely", MemoryShrinkRule.needsConfirmation("x".repeat(4_096), "y"))
        assertFalse("Exactly half is allowed", MemoryShrinkRule.needsConfirmation("x".repeat(5_000), "y".repeat(2_500)))
    }

    @Test
    fun aConflictOffersBothVersionsAndLosesNeither() = runTest {
        val phone = Phone(this, STUDIO)
        val host = MemoryHost(phone, "first")
        val viewModel = memoryViewModel(phone)
        fun editor() = viewModel.uiState.value.memoryV2Editor!!
        fun conflict() {
            viewModel.openMemoryV2Editor(STUDIO, "notes.md")
            runCurrent()
            viewModel.updateMemoryV2DraftContent("mine")
            host.text = "theirs"
            host.revision = "r7"
            phone.errorCode = "conflict"
            viewModel.saveMemoryV2Draft()
            runCurrent()
        }
        conflict()
        assertEquals(MemoryConflict("theirs", "r7"), editor().conflict)
        assertEquals("mine", editor().content)
        assertEquals("The other version is untouched until the person decides", "theirs", host.text)
        assertFalse(editor().canSave)
        viewModel.loadTheirMemory()
        assertEquals("theirs", editor().content)
        assertFalse(editor().dirty)

        host.revision = "r1"
        conflict()
        viewModel.keepMyMemory()
        runCurrent()
        assertEquals("r7", host.writes.last().getString("baseRevision"))
        assertEquals("mine", host.text)
        assertNull(editor().conflict)
    }

    @Test
    fun aFileRemovedMeanwhileCanBeCreatedAgain() = runTest {
        val phone = Phone(this, STUDIO)
        val host = MemoryHost(phone, "first")
        val viewModel = memoryViewModel(phone)
        viewModel.openMemoryV2Editor(STUDIO, "notes.md")
        runCurrent()
        viewModel.updateMemoryV2DraftContent("mine")
        host.revision = ""
        phone.errorCodes = mapOf("memory_write_file" to "conflict", "memory_read_file" to "not_found")
        viewModel.saveMemoryV2Draft()
        runCurrent()
        assertEquals(true, viewModel.uiState.value.memoryV2Editor!!.conflict?.removed)
        viewModel.keepMyMemory()
        runCurrent()
        assertEquals("", host.writes.last().getString("baseRevision"))
        assertEquals("mine", host.text)
    }

    @Test
    fun aRefusedCutFromTheComputerAlsoAsks() = runTest {
        val phone = Phone(this, STUDIO)
        val host = MemoryHost(phone, "first")
        host.revision = "r9"
        phone.errorCode = "failed_precondition"
        phone.errorMessage = "Memory write refused on notes.md: shrinking from 9000 to 5 bytes (99% drop on >4 KiB file)."
        val refused = phone.service.saveMemoryFile(STUDIO, "notes.md", "mine", "r1", allowShrink = false)
        assertTrue("$refused", refused is MemoryWriteOutcome.ShrinkRefused)
        phone.errorMessage = "Memory file notes.md (99999 bytes) exceeds cap (65536 bytes)."
        assertTrue(phone.service.saveMemoryFile(STUDIO, "notes.md", "mine", "r1", allowShrink = false) is MemoryWriteOutcome.Failed)
    }

    @Test
    fun aNewPageIsCreatedOnceAndNeverOverwritesOneThatExists() = runTest {
        val phone = Phone(this, STUDIO)
        val host = MemoryHost(phone, "", revision = "")
        val viewModel = memoryViewModel(phone)
        val page = MemoryNewPages.userMd("User preferences", Instant.parse("2026-12-23T01:02:03Z"))
        viewModel.createMemoryPage(STUDIO, page)
        runCurrent()
        val created = host.writes.single()
        assertEquals("USER.md", created.getString("path"))
        assertEquals("An empty revision means the file must not exist", "", created.getString("baseRevision"))
        assertTrue(created.getString("content").startsWith("---\nkind: concept\ntitle: User preferences\nupdated: 2026-12-23T01:02:03Z\nprovenance: user\n---"))
        assertEquals("USER.md", viewModel.uiState.value.memoryV2Editor?.path)

        host.text = "what is there"
        phone.errorCode = "conflict"
        viewModel.createMemoryPage(STUDIO, page)
        runCurrent()
        assertEquals("what is there", host.text)
        assertEquals("what is there", viewModel.uiState.value.memoryV2Editor?.content)
        assertEquals(MEMORY_PAGE_EXISTS, viewModel.uiState.value.actionErrorMessage)
        assertNotNull(SettingsTextCatalog.exact(MEMORY_PAGE_EXISTS))
    }

    @Test
    fun pageNamesFollowTheComputersRule() {
        fun path(folder: MemoryPageFolder, name: String) = MemoryNewPages.page(folder, name)?.path
        assertEquals("projects/Apollo-Plan.md", path(MemoryPageFolder.PROJECTS, "  Apollo  Plan.md "))
        assertEquals("people/김-지수.md", path(MemoryPageFolder.PEOPLE, "김 지수"))
        assertEquals("bots/scout/MEMORY.md", path(MemoryPageFolder.BOTS, "scout"))
        assertEquals("bots/scout/routines/daily.md", path(MemoryPageFolder.BOTS, "scout/routines/daily"))
        assertEquals("projects/page-con.md", path(MemoryPageFolder.PROJECTS, "con"))
        assertEquals("No way out of the folder", "projects/etc-passwd.md", path(MemoryPageFolder.PROJECTS, "../../etc/passwd"))
        assertNull(path(MemoryPageFolder.PROJECTS, " /// "))
        assertNull(path(MemoryPageFolder.BOTS, "../.."))
        assertTrue(MemoryNewPages.slug("가".repeat(100))!!.toByteArray().size <= 120)
        assertFalse(MemoryNewPages.page(MemoryPageFolder.WORK, "a\nkind: l1")!!.content.contains("\nkind: l1"))
    }

    @Test
    fun memoryIsFilteredByOwner() {
        fun file(path: String) = SettingsMemoryItem(path, path, "concept", path = path)
        val files = listOf("USER.md", "projects/a.md", "bots/scout/MEMORY.md", "bots/scout-2/MEMORY.md").map(::file)
        assertEquals(listOf("scout", "scout-2"), MemoryScopes.botsIn(files))
        assertEquals(files, MemoryScopes.filter(files, MemoryScopes.ALL))
        assertEquals(listOf("USER.md", "projects/a.md"), MemoryScopes.filter(files, MemoryScopes.SHARED).map { it.path })
        assertEquals(listOf("bots/scout/MEMORY.md"), MemoryScopes.filter(files, MemoryScopes.ofBot("scout")).map { it.path })
    }

    // ---- AP-12: colors ----

    @Test
    fun colorChoicesAreSavedAndReadBack() = runTest {
        val phone = Phone(this, STUDIO)
        phone.service.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_HIGH_CONTRAST, true))
        phone.service.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_DIFF_COLORS, GoatDiffColors.BLUE_ORANGE.ordinal))
        assertTrue(phone.service.localSnapshot().appearance.highContrast)
        assertEquals(GoatAccessibilityColors(true, GoatDiffColors.BLUE_ORANGE), readSavedAccessibilityColors(app))
        assertTrue("They need no computer", SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_HIGH_CONTRAST, true).isKeptOnThisPhone)
    }

    @Test
    fun highContrastAndBlueOrangeStayReadableInEveryTheme() {
        for (palette in GoatThemePaletteId.entries) for (dark in listOf(false, true)) {
            val base = GoatThemePalettes.tokensFor(palette, dark)
            assertEquals("No choice changes nothing", base, GoatAccessibilityColors().applyTo(base))
            val name = "$palette dark=$dark"
            val blue = GoatAccessibilityColors(diffColors = GoatDiffColors.BLUE_ORANGE).applyTo(base)
            assertTrue(name, blue.diffAddForeground.blue > blue.diffAddForeground.green && blue.diffRemoveForeground.red > blue.diffRemoveForeground.blue)
            for ((ink, surface) in listOf(blue.diffAddForeground to blue.diffAddSurface, blue.diffRemoveForeground to blue.diffRemoveSurface)) {
                assertTrue(name, goatContrast(ink, surface) >= 4.5f)
            }
            for (choice in GoatDiffColors.entries) {
                val high = GoatAccessibilityColors(true, choice).applyTo(base)
                for (surface in listOf(high.screen, high.card, high.groupedCard)) {
                    for (ink in listOf(high.foreground, high.foregroundMuted, high.foregroundTertiary, high.danger, high.link)) {
                        assertTrue(name, goatContrast(ink, surface) >= 7f)
                    }
                    assertTrue(name, goatContrast(high.border, surface) >= 3f)
                }
                assertTrue(name, goatContrast(high.diffAddForeground, high.diffAddSurface) >= 7f)
                assertTrue(name, goatContrast(high.diffRemoveForeground, high.diffRemoveSurface) >= 7f)
            }
        }
    }

    // ---- GP-16: project defaults ----

    @Test
    fun projectDefaultsAreReadAndSaved() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val sent = mutableListOf<JSONObject>()
        val phone = Phone(this, STUDIO)
        val live = phone.client as LiveViewHostRpc
        val rpc = object : LiveViewHostRpc by live {
            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
                sent += JSONObject(params.toString()).put("method", method).put("computer", environmentId)
                return CoreValueResult.Success("{}")
            }
        }
        val viewModel = ProjectDetailsViewModel(rpc)
        viewModel.follow(setOf(STUDIO))
        phone.emit(
            STUDIO,
            """{"type":"projects","projects":[
                {"id":"p1","title":"App","workspaceRoot":"/app","autoPull":true,"defaultThreadEnvMode":"worktree","defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}},
                {"id":"p2","title":"Old","workspaceRoot":"/old","defaultModelSelection":null}]}""",
        )
        runCurrent()
        val ref = ProjectRef(STUDIO, "p1")
        val project = viewModel.uiState.value.projects.getValue(ref)
        assertEquals(ProjectModel("codex", "gpt-5"), project.defaultModel)
        assertEquals(ProjectWorkspaceMode.WORKTREE, project.workspaceMode)
        assertTrue(project.autoPull)
        assertNull(viewModel.uiState.value.projects.getValue(ProjectRef(STUDIO, "p2")).defaultModel)

        viewModel.saveDefaultModel(ref, ProjectModel("claude", "opus"))
        viewModel.saveDefaultModel(ref, null)
        viewModel.saveWorkspaceMode(ref, ProjectWorkspaceMode.LOCAL)
        viewModel.saveWorkspaceMode(ref, null)
        viewModel.saveAutoPull(ref, false)
        runCurrent()
        assertTrue(sent.all { it.getString("method") == "update_project" && it.getString("projectId") == "p1" && it.getString("computer") == STUDIO })
        assertEquals("""{"instanceId":"claude","model":"opus"}""", sent[0].getJSONObject("defaultModelSelection").toString())
        assertTrue("Null clears the choice; a missing key would keep it", sent[1].has("defaultModelSelection") && sent[1].isNull("defaultModelSelection"))
        assertEquals("local", sent[2].getString("defaultThreadEnvMode"))
        assertTrue(sent[3].has("defaultThreadEnvMode") && sent[3].isNull("defaultThreadEnvMode"))
        assertFalse(sent[4].getBoolean("autoPull"))
    }


    // ---- review findings ----

    @Test
    fun signingOutOneComputerInSettingsKeepsTheOthers() = runTest {
        val phone = Phone(this, STUDIO)
        phone.signIn("node-cloud")
        phone.client.cloudAuthController.connectAccountMachine("node-cloud")
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf(STUDIO)))
        phone.http = { _, _, _ -> 200 to "{}" }
        phone.service.apply(SettingsMutation.RunConfirmed(SettingsConfirmation.SignOut("Jun", "Studio")))
        runCurrent()
        assertTrue(phone.posts.any { it.first == "/api/account/logout" })
        assertEquals("The row says: this machine only", setOf(STUDIO, "env-node-cloud"), phone.saved())
    }

    @Test
    fun aQrPairingWithANewNodeIdStaysAfterSigningOut() = runTest {
        val phone = Phone(this, STUDIO)
        phone.signIn("node-new")
        phone.bridge.accountPhoneAdmitHandler = { _, _, _, _ -> """{"admitted":true,"environmentId":"$STUDIO","deviceId":"d"}""" }
        phone.client.cloudAuthController.connectAccountMachine("node-new")
        phone.client.cloudAuthController.signOutAccount()
        runCurrent()
        assertEquals(setOf(STUDIO), phone.saved())
    }

    @Test
    fun anEmptyRevisionReachesTheComputerOnEveryPath() = runTest {
        val phone = Phone(this, STUDIO)
        phone.service.writeMemoryFile(STUDIO, "notes.md", "text", "")
        val sent = JSONObject(phone.bridge.sentRpcs.single { it.method == "memory_write_file" }.paramsJson)
        assertEquals("Without it the computer overwrites a file that exists", "", sent.optString("baseRevision", "missing"))
    }

    @Test
    fun textTypedWhileAPageIsCreatedStays() = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val answer = kotlinx.coroutines.CompletableDeferred<Unit>()
        val service = object : SettingsSuiteService by PreviewSettingsSuiteService(), SettingsMemoryWriter {
            override suspend fun readMemoryFile(environmentId: String, path: String) =
                M4CResult.Success(SettingsMemoryV2FileDraft(environmentId, path, "old", baseRevision = "r1"))
            override suspend fun saveMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?, allowShrink: Boolean): MemoryWriteOutcome {
                answer.await()
                return MemoryWriteOutcome.Saved(previewSnapshot(), SettingsMemoryV2FileDraft(environmentId, path, content, baseRevision = "r2"))
            }
        }
        val viewModel = SettingsSuiteViewModel(service)
        viewModel.openMemoryV2Editor(STUDIO, "notes.md")
        runCurrent()
        viewModel.createMemoryPage(STUDIO, NewMemoryPage("projects/a.md", "new"))
        viewModel.updateMemoryV2DraftContent("typed meanwhile")
        answer.complete(Unit)
        runCurrent()
        assertEquals("notes.md" to "typed meanwhile", viewModel.uiState.value.memoryV2Editor?.let { it.path to it.content })
    }

    @Test
    fun aComputerThatCannotAnswerIsNotAskedForEverySwitch() = runTest {
        val phone = Phone(this, STUDIO)
        phone.bridge.rpcResponder = { rpc -> (rpc.method != "computer_use_permissions") to "{}" }
        repeat(3) { phone.service.loadSnapshot() }
        assertEquals(1, phone.bridge.sentRpcs.count { it.method == "computer_use_permissions" })
    }

    // ---- helpers ----

    private fun previewSnapshot() = SettingsSuiteSnapshot(
        account = SettingsAccountState(true, "Jun", "", "", "Google", SettingsAccountPlan.FREE, true, "Mac Studio", false, 0),
    )

    private fun request(
        id: String?,
        workspace: ScheduledTaskWorkspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
        threadMode: ScheduledTaskThreadMode? = ScheduledTaskThreadMode.NEW_THREAD,
        threadId: String? = null,
    ) = ScheduledTaskUpsertRequest(
        id = id, requireExisting = id != null, title = "Check", prompt = "Check it", projectId = "proj-1",
        modelSelection = ScheduledTaskModelSelection("codex", "gpt-5"), schedule = ScheduledTaskSchedule.FixedTime("09:00"),
        enabled = true, threadId = threadId, threadMode = threadMode, workspaceStrategy = workspace,
        runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
    )

    private fun task(id: String, facts: String) =
        """{"scheduledTaskId":"$id","title":"$id","prompt":"p","enabled":true,"projectId":"proj-1","schedule":{"type":"interval","everyMs":600000},$facts}"""

    private fun fleet(nodeId: String, name: String) =
        """{"type":"fleet_summary","machines":[{"machine":{"nodeId":"$nodeId","name":"$name"},"state":"online"}]}"""

    /** A phone with one connected session per computer in [computers]; the first one is active. */
    private class Phone(private val scope: TestScope, vararg computers: String) {
        val bridge = FakeNativeClientBridge()
        var http: (method: String, path: String, body: String?) -> Pair<Int, String> = { _, _, _ -> 404 to "{}" }
        val posts = mutableListOf<Pair<String, String>>()
        /** The code of a refused request, for every method or for one. */
        var errorCode: String? = null
        var errorCodes: Map<String, String> = emptyMap()
        var errorMessage: String? = null
        private val sockets = HashMap<String, String>()
        val store = object : SecureSecretStore {
            private val data = LinkedHashMap<String, String>()
            override fun contains(key: String) = key in data
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean = true.also { data[key] = value }
            override fun remove(key: String) = data.remove(key) != null
        }
        val client: LiveGoatCoreClient
        val service: LiveSettingsSuiteService

        init {
            val app = ApplicationProvider.getApplicationContext<Context>()
            val saved = JSONArray()
            for (id in computers) saved.put(
                JSONObject().put("environmentId", id).put("label", id).put("nodeId", "node-$id")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-$id").put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            )
            store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, saved.toString())
            client = LiveGoatCoreClient(
                penChannel = PenChannel.DEV, bridge = RefusalCodes(bridge), secretStore = store,
                ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler), applicationContext = app,
                browserLauncher = { true },
                cloudHttpTransport = object : CloudAuthHttpTransport {
                    override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) = CloudHttpResponse(200, """{"ok":true,"deviceCode":"dc","userCode":"uc"}""")
                    override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
                },
                penHttpExecutor = { req, bytes ->
                    val path = req.optString("path")
                    val body = bytes?.toString(Charsets.UTF_8)
                    if (req.optString("method") == "POST") posts += path to body.orEmpty()
                    val (status, answer) = http(req.optString("method", "GET"), path, body)
                    req.optString("sinkPath").takeIf { it.isNotBlank() }?.let { java.io.File(it).writeText(answer) }
                    JSONObject().put("status", status).put("body", answer).put("bytesWritten", answer.length.toLong())
                },
            )
            scope.testScheduler.advanceTimeBy(20_000L)
            scope.runCurrent()
            SettingsSuiteViewModelHolder().forClient(client, app)
            computers.forEachIndexed { index, id ->
                val socket = bridge.openedManagedSockets.last { it.first == id }.second.socketId
                sockets[id] = socket
                bridge.emitChange(
                    NativeClientChange(
                        revision = index + 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id,
                        socketId = socket, attachmentEpoch = index + 1L, connected = true,
                    ),
                )
                scope.runCurrent()
                bridge.emit(
                    id,
                    """{"type":"phone_hello","environmentId":"$id","label":"$id","phoneId":"phone-$id",
                       "scopes":["orchestration:read","orchestration:operate","settings:write","memory:read","memory:write"]}""",
                )
                scope.runCurrent()
            }
            bridge.rpcResponder = { _ -> true to "{}" }
            service = client.settingsSuite as LiveSettingsSuiteService
        }

        fun FakeNativeClientBridge.emit(id: String, frame: String) =
            emitInboundFrame(id, sockets.getValue(id), JSONObject(frame).toString())

        /** The fake answers a refusal without its code, which the computer always sends. */
        private inner class RefusalCodes(private val fake: FakeNativeClientBridge) : NativeClientBridge by fake {
            override fun drainChanges(byteBudget: Long) = fake.drainChanges(byteBudget).let { batch ->
                batch.copy(
                    changes = batch.changes.map { change ->
                        if (change.kind != NativeChangeKind.RPC_RESPONSE_RECEIVED || change.ok) change
                        else change.copy(errorCodeText = errorCodes[change.method] ?: errorCode, errorMessage = errorMessage)
                    },
                )
            }
        }

        /** The client's own pairing controller, whose callback runs for every pairing. */
        val pairing: LiveGoatCoreClientPairing
            get() = LiveGoatCoreClient::class.java.getDeclaredField("pairingController").apply { isAccessible = true }.get(client) as LiveGoatCoreClientPairing

        fun saved(): Set<String> = JSONArray(store.getString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS)!!).let { all ->
            (0 until all.length()).mapTo(HashSet()) { all.getJSONObject(it).getString("environmentId") }
        }

        suspend fun signIn(vararg nodes: String) {
            val members = JSONArray()
            for (node in nodes) members.put(JSONObject().put("nodeId", node).put("name", node).put("noisePub", "pub").put("relays", JSONArray().put("wss://relay.example")))
            bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc","userCode":"uc"}""" }
            bridge.deviceTokenPollHandler = { _, _, _ ->
                JSONObject().put("pending", false).put("accountId", "acct").put("assertionJson", "{}").put("members", members).toString()
            }
            bridge.accountPhoneAdmitHandler = { dial, _, _, _ -> """{"admitted":true,"environmentId":"env-${dial.nodeId}","deviceId":"d"}""" }
            val auth = client.cloudAuthController
            check(auth.beginAccountSignIn("google") == CoreActionResult.Accepted) { "sign-in did not start: ${auth.accountSession.value.error}" }
            val state = auth.pendingAuthUrl!!.substringAfter("state=").substringBefore("&")
            val done = auth.completeOAuthCallback("${MobileOAuthContract.defaultRedirectUri()}?state=$state&handoff=h-1")
            check(done is CoreValueResult.Success) { "sign-in failed: $done" }
        }

        fun disconnect(id: String) {
            bridge.emitChange(
                NativeClientChange(
                    revision = 99L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id,
                    socketId = sockets.getValue(id), attachmentEpoch = 0L, connected = false, closeCode = 1006,
                ),
            )
            scope.runCurrent()
        }

        fun tasks(vararg rows: String) {
            bridge.rpcResponder = { rpc ->
                true to if (rpc.method == "list_scheduled_tasks") """{"scheduledTasks":[${rows.joinToString(",")}]}""" else "{}"
            }
        }

        suspend fun catalog() = (service.loadScheduledTaskEditorData() as M4CResult.Success).value
    }

    private fun Phone.emit(id: String, frame: String) = with(this) { bridge.emit(id, frame) }

    private companion object {
        const val STUDIO = "env-studio-1"
        const val MINI = "env-mini-2"

        /** crates/goat2-contracts/src/subscribe/closed_frames.rs CreateScheduledTask, without the ids the transport adds. */
        val CREATE_TASK_KEYS = setOf(
            "projectId", "title", "prompt", "schedule", "notificationPolicy", "enabled", "boundThreadId", "freshSession", "gateScript", "gateTimeoutMs",
        )
        val UPDATE_TASK_KEYS = CREATE_TASK_KEYS - "projectId" + "scheduledTaskId"
    }
}
