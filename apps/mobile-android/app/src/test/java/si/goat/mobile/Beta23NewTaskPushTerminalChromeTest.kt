package si.goat.mobile

import android.app.Application
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.database.MatrixCursor
import android.graphics.Bitmap
import android.graphics.Canvas
import android.net.Uri
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.Density
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayInputStream
import java.io.File
import java.time.Duration
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.util.ReflectionHelpers
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.OutboxAttachmentUploadHelper
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.components.GoatCompactChip
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTextAppearanceStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.terminal.TerminalScreen
import si.goat.mobile.features.devtools.terminal.TerminalViewModel
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.DurableAttachmentCopies
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.list.ThreadsInlineSearchRow
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskProjectScreen
import si.goat.mobile.features.threads.newtask.NewTaskRuntime
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.PromptLinkRepository
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence
import si.goat.mobile.features.threads.newtask.deriveProjectEmptyState
import si.goat.mobile.features.threads.newtask.findPromptLinkProjects
import si.goat.mobile.features.threads.newtask.pastedImageAttachments
import si.goat.mobile.features.threads.newtask.promptLinkWaitsForMachines
import si.goat.mobile.navigation.DecisionTargetRoute
import si.goat.mobile.navigation.DockComposer
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.WorkspaceMuseDock
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import si.goat.mobile.navigation.open
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.navigation.withPairedMachine
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .23 lane A5: prompt links, shares, relayed terminals, push taps, the dock and the Threads search. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi", application = Application::class)
class Beta23NewTaskPushTerminalChromeTest {
    private val app: Application get() = ApplicationProvider.getApplicationContext()
    private val cleanups = ArrayDeque<() -> Unit>()

    @Before
    fun setUp() {
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        IncomingShareIntentInbox.clear()
        SharedFiles.reset()
        Robolectric.buildContentProvider(SharedFiles::class.java).create(SharedFiles.AUTHORITY)
    }

    @After
    fun tearDown() {
        while (cleanups.isNotEmpty()) cleanups.removeLast().invoke()
        IncomingShareIntentInbox.clear()
        GoatTextAppearanceStore.resetForTests()
        idle()
    }

    // ---- E2E-01: a cold link waits for the machines ----

    @Test
    fun aColdLinkWaitsUntilTheMachineIsConnectedAndHasSentItsProjects() = phoneTest { phone ->
        fun catalog() = phone.client.newTaskCatalog.value
        assertEquals(NewTaskConnectionPhase.CONNECTING, catalog().environments.single().phase)
        assertTrue("dialing holds the link", promptLinkWaitsForMachines(catalog()))

        phone.connect()
        assertEquals(NewTaskConnectionPhase.CONNECTED, catalog().environments.single().phase)
        assertEquals(setOf(HUB), catalog().pendingProjectEnvironmentIds)
        assertTrue("its projects are still on the way", promptLinkWaitsForMachines(catalog()))

        phone.projects()
        assertEquals(emptySet<String>(), catalog().pendingProjectEnvironmentIds)
        assertFalse(promptLinkWaitsForMachines(catalog()))
    }

    @Test
    fun aMachineThatKeepsFailingDoesNotHoldTheLink() = phoneTest { phone ->
        phone.close(phone.lastSocket(), 1006)
        assertTrue("one failed dial is tried again", promptLinkWaitsForMachines(phone.client.newTaskCatalog.value))
        advanceTimeBy(30_500L)
        runCurrent()
        phone.close(phone.lastSocket(), 1006)
        assertEquals(NewTaskConnectionPhase.OFFLINE, phone.client.newTaskCatalog.value.environments.single().phase)
        assertFalse(promptLinkWaitsForMachines(phone.client.newTaskCatalog.value))
    }

    @Test
    fun aMachineThePhoneDoesNotDialByItselfNeverHoldsTheLink() = phoneTest(ids = listOf(HUB, "second", "third")) { phone ->
        fun phases() = phone.client.newTaskCatalog.value.environments.associate { it.environmentId to it.phase }
        assertEquals(mapOf(HUB to NewTaskConnectionPhase.CONNECTING, "second" to NewTaskConnectionPhase.OFFLINE, "third" to NewTaskConnectionPhase.OFFLINE), phases())
        phone.connect()
        phone.projects()
        assertFalse(promptLinkWaitsForMachines(phone.client.newTaskCatalog.value))
    }

    @Test
    fun theChooserSaysThatProjectsAreOnTheirWay() = phoneTest { phone ->
        assertTrue("dialing", deriveProjectEmptyState(phone.client.newTaskCatalog.value).loading)
        phone.connect()
        assertTrue("connected, projects to come", deriveProjectEmptyState(phone.client.newTaskCatalog.value).loading)
        phone.frame(JSONObject().put("type", "projects").put("projects", JSONArray()))
        assertFalse("the machine has none", deriveProjectEmptyState(phone.client.newTaskCatalog.value).loading)
    }

    @Test
    fun aPhoneWithoutMachinesDoesNotWaitForever() = phoneTest(ids = emptyList()) { phone ->
        assertFalse(promptLinkWaitsForMachines(phone.client.newTaskCatalog.value))
    }

    @Test
    fun aLinkThatFoundNoMachineOpensOnceOneConnects() {
        val client = CatalogClient(NewTaskCatalog(attached = true, hasConnections = true, environments = listOf(machine(NewTaskConnectionPhase.OFFLINE))))
        val navigator = linkNavigator("goat2://new?prompt=Fix%20it&repo=acme/widgets")
        val activity = render { LinkScreen(navigator, client) }
        assertTrue("still on the chooser", navigator.topRoute is GoatRoute.NewTaskProject)
        assertTrue(allTexts().toString(), app.getString(R.string.b23_link_no_machine_title) in allTexts())
        assertFalse("nothing is claimed about the repository", allTexts().any { "You don't have" in it })

        client.catalog.value = NewTaskCatalog(
            attached = true, hasConnections = true, hasLoadedProjects = true,
            environments = listOf(machine(NewTaskConnectionPhase.CONNECTED)),
            projects = listOf(NewTaskProject(HUB, "p1", "widgets", "/work/widgets", repositoryKey = "github.com/acme/widgets")),
        )
        idle()
        nodes(activity)
        val draft = ((navigator.topRoute as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft
        assertEquals(HUB to "p1", draft?.environmentId to draft?.projectId)
        assertEquals("one draft, once", 2, navigator.stack.size)
    }

    // ---- E2E-02: links find their repository ----

    @Test
    fun theLiveCatalogNamesTheRepositoryOfEveryProject() = phoneTest { phone ->
        phone.connect()
        phone.projects()
        val project = phone.client.newTaskCatalog.value.projects.single()
        assertEquals("github.com/acme/widgets", project.repositoryKey)
        assertEquals("copies on several machines share it", "github.com/acme/widgets", project.scopeKey)
        assertEquals(listOf("p1"), findPromptLinkProjects(listOf(project), PromptLinkRepository("Acme", "Widgets")).map { it.id })
    }

    @Test
    fun aFleetMachinesProjectsNameTheirRepositoryToo() = phoneTest { phone ->
        phone.connect()
        phone.projects()
        phone.fleet("online")
        val options = JSONObject().put("machineNewThreadOptions", JSONObject().put("projects", JSONArray().put(project("remote-1"))))
        phone.bridge.rpcResponder = { true to options.toString() }
        phone.client.openNewTaskFleetMachine(HUB, PEER)
        val remote = phone.client.newTaskCatalog.value.projects.single { it.environmentId == PEER }
        assertEquals("github.com/acme/widgets", remote.repositoryKey)
    }

    // ---- E2E-06: shares outlive the process ----

    @Test
    fun aShareWaitsOnDiskWithItsFilesUntilItIsUsed() {
        val picture = SharedFiles.put("photo.png", "image/png", byteArrayOf(1, 2, 3))
        share("Look at this", listOf(picture))
        awaitTrue("the file is copied") { IncomingShareIntentInbox.pending().singleOrNull()?.attachments?.single()?.uri?.startsWith("file:") == true }

        SharedFiles.revokeAll()
        IncomingShareIntentInbox.forgetProcessForTests()
        assertTrue(IncomingShareIntentInbox.pending().isEmpty())
        IncomingShareIntentInbox.restore(app)
        val restored = IncomingShareIntentInbox.pending().single()
        assertEquals("Look at this", restored.text)
        val file = restored.attachments.single()
        assertEquals("photo.png" to "image/png", file.name to file.mimeType)
        assertArrayEquals(byteArrayOf(1, 2, 3), File(Uri.parse(file.uri).path!!).readBytes())

        IncomingShareIntentInbox.consume(restored.id)
        IncomingShareIntentInbox.forgetProcessForTests()
        IncomingShareIntentInbox.restore(app)
        assertTrue("used once", IncomingShareIntentInbox.pending().isEmpty())
    }

    /** A task reads the share's own copy from then on, so the inbox must not delete it any more. */
    @Test
    fun aTaskThatTakesAShareAsItsCopyLandsKeepsTheFile() {
        val taken = AtomicReference<String?>(null)
        val task = CoroutineScope(Dispatchers.Unconfined).launch {
            IncomingShareIntentInbox.pendingFlow.collect { shares ->
                val share = shares.singleOrNull() ?: return@collect
                val file = share.attachments.single().uri.takeIf { it.startsWith("file:") } ?: return@collect
                taken.set(file)
                IncomingShareIntentInbox.consume(share.id)
            }
        }
        try {
            share("Look at this", listOf(SharedFiles.put("photo.png", "image/png", byteArrayOf(1, 2, 3))))
            awaitTrue("the task took the share") { taken.get() != null && IncomingShareIntentInbox.pending().isEmpty() }
            val file = File(Uri.parse(taken.get()).path!!)
            val until = System.nanoTime() + 1_000_000_000L // A removal runs on a background thread.
            while (file.exists() && System.nanoTime() < until) idle(20)
            assertTrue("the task still has its file", file.exists())
            assertArrayEquals(byteArrayOf(1, 2, 3), file.readBytes())
        } finally {
            task.cancel()
        }
    }

    @Test
    fun onlyAShareAndroidRepeatsIsSkipped() {
        val share = Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_TEXT, "Once")
        assertFalse(MainActivity.isRepeatedShare(share, restored = false))
        assertTrue("the killed activity starts again with the intent it had", MainActivity.isRepeatedShare(share, restored = true))
        assertTrue("so does one opened from Recents", MainActivity.isRepeatedShare(Intent(share).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY), restored = false))
        assertFalse("links are opened as before", MainActivity.isRepeatedShare(Intent(Intent.ACTION_VIEW), restored = true))
        share("The same export", emptyList())
        share("The same export", emptyList())
        assertEquals("sharing twice on purpose gives two", 2, IncomingShareIntentInbox.pending().size)
    }

    @Test
    fun aFileThatWasNotSavedInTimeIsNamedAsLost() {
        val picture = SharedFiles.put("photo.png", "image/png", byteArrayOf(1))
        SharedFiles.revokeAll()
        share("Text stays", listOf(picture))
        IncomingShareIntentInbox.forgetProcessForTests()
        IncomingShareIntentInbox.restore(app)
        awaitTrue("the lost file is dropped") { IncomingShareIntentInbox.pending().singleOrNull()?.attachments?.isEmpty() == true }
        val restored = IncomingShareIntentInbox.pending().single()
        assertEquals("Text stays", restored.text)
        assertTrue(restored.warnings.isNotEmpty())
    }

    @Test
    fun aShareThatWaitsBehindAnOpenDraftIsShownAndCanBeAdded() {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply { registerWorkspaceDestinations(client, ThreadDraftStore(), false) { null } }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val project = client.newTaskCatalog.value.projects.first { !it.isScratch }
        navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft("open-draft", project.environmentId, project.id))))
        val activity = render { GoatNavigationHost(navigator = navigator) {} }
        assertFalse(app.getString(R.string.b23_share_waiting_title) in texts(activity))

        share("From the browser", emptyList())
        idle()
        assertTrue("shown: ${texts(activity)}", app.getString(R.string.b23_share_waiting_title) in texts(activity))
        click(activity, app.getString(R.string.b23_share_add_here))
        val store = ViewModelProvider(activity)[NewTaskFlowHolder::class.java].store
        assertEquals("From the browser", store.get("open-draft").text)
        assertTrue(IncomingShareIntentInbox.pending().isEmpty())
        assertFalse(app.getString(R.string.b23_share_waiting_title) in texts(activity))
        store.remove("open-draft")
    }

    // ---- E2E-26: image formats ----

    @Test
    fun svgBmpTiffAndAvifAreUploadedAsFilesTheHostTakes() = runBlocking {
        for ((name, mime) in listOf("logo.svg" to "image/svg+xml", "scan.bmp" to "image/bmp", "scan.tiff" to "image/tiff", "photo.avif" to "image/avif")) {
            val uploaded = upload(name, mime)
            assertEquals(name, "file" to mime, uploaded.getString("type") to uploaded.getString("mimeType"))
        }
        assertEquals("the types a model reads stay images", "image", upload("photo.png", "image/png").getString("type"))
    }

    @Test
    fun aFileWithoutATypeIsUploadedByItsName() = runBlocking {
        assertEquals("image/avif", upload("photo.avif", null).getString("mimeType"))
        assertEquals("application/octet-stream", upload("notes.zzz", null).getString("mimeType"))
    }

    @Test
    fun thePasteboardTakesTheSameFormats() {
        val uris = listOf("a.svg" to "image/svg+xml", "b.bmp" to "image/bmp", "c.tiff" to "image/tiff", "d.avif" to "image/avif")
            .map { (name, mime) -> SharedFiles.put(name, mime, byteArrayOf(1)) }
        val page = SharedFiles.put("page.html", "text/html", byteArrayOf(1))
        assertEquals(listOf("a.svg", "b.bmp", "c.tiff", "d.avif"), pastedImageAttachments(app, uris + page).map { it.name })
    }

    // ---- E2E-27: a queued message keeps its files ----

    @Test
    fun aQueuedMessageHoldsItsOwnFilesBeforeItSaysQueued() {
        val gate = CountDownLatch(1)
        val picture = SharedFiles.put("slow.png", "image/png", byteArrayOf(7, 8), gate)
        val (runtime, client) = offlineRuntime()
        runtime.store.update("queued-1") {
            it.copy(project = NewTaskProjectRef(HUB, "p1"), text = "go", selection = ComposerSelection("m1", "Model"), attachments = listOf(attachment(picture)))
        }
        val answer = startSend(runtime, client, "queued-1")
        idle()
        assertFalse("the file is still being copied", answer.isCompleted)
        assertEquals(null, runtime.store.get("queued-1").queued)
        gate.countDown()
        awaitTrue("the send answers") { answer.isCompleted }
        assertEquals(NewTaskStartOutcome.Queued, answer.getCompleted())
        SharedFiles.revokeAll()
        val saved = SharedPreferencesNewTaskDraftPersistence(app.getSharedPreferences("goat_new_task_drafts", Context.MODE_PRIVATE))
            .load().single { it.first.requestId == "queued-1" }.first
        assertTrue(saved.queued != null)
        assertArrayEquals(byteArrayOf(7, 8), File(Uri.parse(saved.attachments.single().uriString).path!!).readBytes())
        runtime.store.remove("queued-1")
    }

    @Test
    fun aFileThatCannotBeReadIsNotQueued() {
        val picture = SharedFiles.put("gone.png", "image/png", byteArrayOf(7))
        SharedFiles.revokeAll()
        val (runtime, client) = offlineRuntime()
        runtime.store.update("queued-2") {
            it.copy(project = NewTaskProjectRef(HUB, "p1"), text = "go", selection = ComposerSelection("m1", "Model"), attachments = listOf(attachment(picture)))
        }
        val outcome = send(runtime, client, "queued-2")
        assertTrue(outcome.toString(), outcome is NewTaskStartOutcome.Refused && "gone.png" in outcome.message)
        assertEquals("the draft stays", null, runtime.store.get("queued-2").queued)
        assertFalse(runtime.store.get("queued-2").submitting)
        runtime.store.remove("queued-2")
    }

    @Test
    fun anOfflineMessageInAThreadHoldsItsOwnFilesToo() {
        val gate = CountDownLatch(1)
        val picture = attachment(SharedFiles.put("chat.png", "image/png", byteArrayOf(4, 5), gate))
        val drafts = ThreadDraftStore()
        drafts.mutate("env::thr") { it.copy(attachments = listOf(picture)) }
        DurableAttachmentCopies.keepPicked(app, "env::thr", listOf(picture), drafts)
        val queued = CoroutineScope(Dispatchers.Main.immediate).async { OutboxAttachmentUploadHelper.encodeOfflineAttachments(listOf(picture)) }
        idle()
        assertFalse("waits for the copy", queued.isCompleted)
        // The composer is emptied by the send.
        drafts.mutate("env::thr") { it.copy(attachments = emptyList()) }
        gate.countDown()
        awaitTrue("the message is ready") { queued.isCompleted }
        SharedFiles.revokeAll()
        val pending = (queued.getCompleted() as CoreValueResult.Success).value.pendingLocal.getJSONObject(0)
        val copy = File(Uri.parse(pending.getString("uriString")).path!!)
        repeat(20) { idle(20) }
        assertArrayEquals(byteArrayOf(4, 5), copy.readBytes())
    }

    // ---- E2E-15: terminals behind a Hub ----

    @Test
    fun aRelayedTerminalComesBackAfterItsMachineWasUnreachable() = phoneTest { phone ->
        val terminal = phone.openPeerTerminal(this)
        assertEquals(TerminalStatus.RUNNING, terminal.uiState.value.activeSession?.status)
        phone.terminalFailed()
        assertEquals("the screen says so", TerminalStatus.RECONNECTING, terminal.uiState.value.activeSession?.status)
        advanceTimeBy(1_100L)
        runCurrent()
        assertEquals("first retry after 1 s", 2, phone.terminalSubscriptions())
        phone.terminalFailed()
        advanceTimeBy(1_100L)
        runCurrent()
        assertEquals("the second one waits 2 s", 2, phone.terminalSubscriptions())
        advanceTimeBy(1_000L)
        runCurrent()
        assertEquals(3, phone.terminalSubscriptions())
        phone.terminalAttached()
        assertEquals(TerminalStatus.RUNNING, terminal.uiState.value.activeSession?.status)
        advanceTimeBy(120_000L)
        runCurrent()
        assertEquals("attached: no more retries", 3, phone.terminalSubscriptions())
        terminal.onCleared()
    }

    @Test
    fun aRelayedTerminalComesBackAfterTheHubItselfWasAway() = phoneTest { phone ->
        val terminal = phone.openPeerTerminal(this)
        phone.close(phone.lastSocket(), 1006)
        advanceTimeBy(5_000L)
        runCurrent()
        phone.connect()
        // The Hub is back before it reached the machine again.
        phone.terminalFailed()
        val before = phone.terminalSubscriptions()
        phone.fleet("online")
        assertEquals(before + 1, phone.terminalSubscriptions())
        phone.terminalAttached()
        assertEquals(TerminalStatus.RUNNING, terminal.uiState.value.activeSession?.status)
        terminal.onCleared()
    }

    @Test
    fun aRelayedTerminalResumesAtOnceWhenTheFleetReportsItsMachineBack() = phoneTest { phone ->
        val terminal = phone.openPeerTerminal(this)
        repeat(6) {
            phone.terminalFailed()
            advanceTimeBy(30_500L)
            runCurrent()
        }
        phone.fleet("offline")
        phone.terminalFailed()
        val before = phone.terminalSubscriptions()
        phone.fleet("online")
        assertEquals(before + 1, phone.terminalSubscriptions())
        terminal.onCleared()
    }

    @Test
    fun anErrorThatWillNotPassIsShownInsteadOfRetried() = phoneTest { phone ->
        val terminal = phone.openPeerTerminal(this)
        phone.terminalFailed()
        phone.terminalFailed(code = "remote_outdated", message = "Peer runs an older GOAT 2")
        advanceTimeBy(60_000L)
        runCurrent()
        assertEquals(1, phone.terminalSubscriptions())
        assertEquals("Peer runs an older GOAT 2", terminal.uiState.value.bannerMessage)
        assertEquals("not reconnecting any more", TerminalStatus.ERROR, terminal.uiState.value.activeSession?.status)
        terminal.onCleared()
    }

    // ---- E2E-17: push taps name the machine by its Pen id ----

    @Test
    fun aTappedPushOpensTheThreadOfThePairedMachine() = phoneTest { phone ->
        val navigator = WorkspaceTabViewModelsHolder().navigator(GoatNavigationState(), phone.client, false)
        navigator.open(pushUrl("node-hub", "kind" to "turn_completed", "threadId" to "thr-1"))
        assertEquals(GoatThreadRef(HUB, "thr-1"), navigator.topRoute?.threadRef)
        navigator.open(pushUrl("node-hub", "kind" to "bot_reply", "botId" to "bot-1"))
        assertEquals(GoatRoute.GoatBot("bot-1", HUB), navigator.topRoute)
        navigator.open(pushUrl("node-hub", "kind" to "needs_you", "requestId" to "req-1"))
        assertEquals(HUB, (navigator.topRoute as DecisionTargetRoute).target.environmentId)
        navigator.open(pushUrl("node-hub", "kind" to "artifact", "artifactId" to "art-1"))
        assertEquals(HUB, (navigator.topRoute as GoatRoute.ArtifactViewer).params["environmentId"])
        navigator.open(pushUrl("someone-else", "kind" to "turn_completed", "threadId" to "thr-9"))
        assertEquals("an unknown machine is left as it is", GoatThreadRef("someone-else", "thr-9"), navigator.topRoute?.threadRef)
    }

    @Test
    fun aPushIsPostedUnderThePairedMachineSoLaterFramesFindIt() = phoneTest { phone ->
        val data = mapOf("environmentId" to "node-hub", "threadId" to "node-hub::thr-1", "kind" to "turn_completed")
        assertEquals(mapOf("environmentId" to HUB, "threadId" to "$HUB::thr-1", "kind" to "turn_completed"), data.withPairedMachine(phone.client))
        val known = mapOf("environmentId" to HUB, "goat" to "{\"threadId\":\"thr-1\"}")
        assertTrue("nothing to rename: the payload stays as it came", known === known.withPairedMachine(phone.client))
    }

    @Test
    fun aThreadOpenedBeforeItsMachineIsKnownMovesToItOnceTheMachineSaysHello() = phoneTest { phone ->
        val navigator = WorkspaceTabViewModelsHolder().navigator(GoatNavigationState(), phone.client, false)
        navigator.open(pushUrl("host-device-id", "kind" to "turn_completed", "threadId" to "thr-1"))
        val key = navigator.stack.single().key
        assertTrue(navigator.awaitsMachine)
        phone.connect()
        phone.frame(JSONObject().put("type", "phone_hello").put("environmentId", "host-device-id").put("label", "Hub"))
        navigator.followMachineIds()
        assertEquals(GoatThreadRef(HUB, "thr-1"), navigator.topRoute?.threadRef)
        assertEquals("the same screen", key, navigator.stack.single().key)
        assertFalse(navigator.awaitsMachine)
        navigator.open(pushUrl("node-hub", "kind" to "turn_completed", "threadId" to "thr-2"))
        assertFalse("a known machine is not waited for", navigator.awaitsMachine)
    }

    // ---- Live QA #2, #6, #7 ----

    @Test
    fun nothingBehindTheDockShowsThroughIt() {
        for (dark in listOf(false, true)) {
            fun shot(behind: Color): Pair<Bitmap, List<androidx.compose.ui.geometry.Rect>> {
                val activity = render(dark) {
                    Box(Modifier.fillMaxSize().background(behind), contentAlignment = Alignment.BottomCenter) {
                        WorkspaceMuseDock(WorkspaceTab.THREADS, 0, DockComposer.NEW_THREAD, {}, {})
                    }
                }
                val labels = listOf(R.string.action_new_thread, R.string.tab_threads, R.string.tab_library).map(app::getString)
                val areas = nodes(activity).filter { node -> labels.any { it in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() } }.map { it.boundsInRoot }
                assertEquals(3, areas.size)
                return bitmap(activity) to areas
            }
            val (onBlack, areas) = shot(Color.Black)
            val (onWhite, _) = shot(Color.White)
            // The outermost corners of the row lie outside the dock's own round corners.
            for (area in areas) for (x in area.left.toInt() + 48..area.right.toInt() - 48 step 9) for (y in area.top.toInt() + 6..area.bottom.toInt() - 6 step 9) {
                assertEquals("dark=$dark at $x,$y", Integer.toHexString(onBlack.getPixel(x, y)), Integer.toHexString(onWhite.getPixel(x, y)))
            }
        }
    }

    @Test
    fun theTerminalMenuSaysLineWrapWhetherItIsOnOrOff() {
        val activity = render { TerminalScreen("thread-1", PreviewGoatCoreClient(), {}) }
        fun wrapItem(): SemanticsNode {
            click(activity, "Terminal options")
            val items = popupNodes().filter { it.config.getOrNull(SemanticsActions.OnClick) != null && "line wrap" in it.label().lowercase() }
            assertEquals("menu: ${popupNodes().map { it.label() }}", 1, items.size)
            return items.single()
        }
        val on = wrapItem()
        assertEquals("Line wrap", on.label().trim())
        on.config[SemanticsActions.OnClick].action?.invoke()
        idle()
        assertEquals("Line wrap", wrapItem().label().trim())
    }

    @Test
    fun lineWrapIsTranslatedInEveryLanguage() {
        val words = listOf("en", "ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru").associateWith { tag ->
            val config = Configuration(app.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) }
            app.createConfigurationContext(config).getString(R.string.b23_terminal_line_wrap)
        }
        assertEquals("$words", 9, words.values.toSet().size)
        assertEquals("줄 바꿈", words["ko"])
    }

    @Test
    fun theTerminalsChipGrowsWithTheLargestText() {
        val label = "Terminals 12"
        fun layout(size: Int, fontScale: Float): TextLayoutResult {
            GoatTextAppearanceStore.attach(app)
            GoatTextAppearanceStore.publish(app) { GoatTextAppearance(textSizePt = size) }
            val activity = render {
                val density = LocalDensity.current
                CompositionLocalProvider(LocalDensity provides Density(density.density, fontScale)) {
                    Box { GoatCompactChip(label = label, selected = true, onClick = {}) }
                }
            }
            val node = nodes(activity).first { n -> n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } }
            return mutableListOf<TextLayoutResult>().also { node.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(it) }.single()
        }
        val normal = layout(16, 1f)
        val large = layout(22, 2f)
        assertEquals(13f, normal.layoutInput.style.fontSize.value)
        assertEquals("the reader's text size", 18f, large.layoutInput.style.fontSize.value)
        assertTrue("cut off at the largest size: ${large.size}", large.size.width >= large.multiParagraph.maxIntrinsicWidth.toInt() && !large.isLineEllipsized(0))
    }

    // ---- UX-11: Hangul in the Threads search ----

    @Test
    fun hangulStaysWholeWhileTheListCatchesUp() {
        // The list's state arrives late, as it does from a flow that is busy with a large list.
        var shown by mutableStateOf("")
        val typed = mutableListOf<String>()
        val activity = render { ThreadsInlineSearchRow(query = shown, onQueryChange = { typed += it }, onClear = {}, onCancelSearch = {}) }
        val keyboard = openKeyboard(activity)
        fun compose(text: String) { keyboard.setComposingText(text, 1); idle(20) }
        compose("ㅎ")
        compose("하")
        shown = "ㅎ"
        idle()
        assertEquals("하", editable(activity))
        compose("한")
        shown = "하"
        idle()
        assertEquals("한", editable(activity))
        keyboard.commitText("한", 1)
        idle(20)
        compose("ㄱ")
        compose("그")
        shown = "한"
        idle()
        compose("글")
        keyboard.commitText("글", 1)
        idle(20)
        shown = "한글"
        idle()
        assertEquals("한글", editable(activity))
        assertEquals("한글", typed.last())

        // Backspace returns to an earlier text, and the text in between arrives last.
        compose("가")
        compose("각")
        compose("가")
        shown = "한글가"
        idle()
        shown = "한글각"
        idle()
        assertEquals("한글가", editable(activity))
        compose("간")
        assertEquals("한글간", editable(activity))
        shown = "한글간"
        idle()

        shown = ""
        idle()
        assertEquals("a search cleared elsewhere clears the field", "", editable(activity))
    }

    // ---- The phone and its paired computer ----

    private class MemoryStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private inner class Phone(val scope: TestScope, ids: List<String>) {
        val bridge = FakeNativeClientBridge()
        private var revision = 0L
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = pairedStore(ids),
            ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler), clockMs = { START_MS + scope.testScheduler.currentTime },
        ).also { it.runtime.frames.hostFrameRouterOverride = ::routed }

        fun lastSocket() = bridge.openedManagedSockets.last { it.first == HUB }.second.socketId

        private fun state(socketId: String, connected: Boolean, code: Int? = null) {
            revision += 1L
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = HUB, socketId = socketId,
                    connected = connected, attachmentEpoch = if (connected) revision else 0L, closeCode = code, revision = revision,
                ),
            )
            scope.runCurrent()
        }

        fun connect() = state(lastSocket(), connected = true)

        fun close(socketId: String, code: Int) {
            bridge.emitCloseDetail(HUB, socketId, code, "", null)
            state(socketId, connected = false, code = code)
        }

        fun frame(json: JSONObject) {
            bridge.emitInboundFrame(HUB, lastSocket(), json.toString())
            scope.runCurrent()
        }

        fun projects() = frame(JSONObject().put("type", "projects").put("projects", JSONArray().put(project("p1"))))

        fun fleet(state: String) = frame(
            JSONObject().put("type", "fleet_summary").put("subId", "fleet").put("seq", ++revision)
                .put("machines", JSONArray().put(JSONObject().put("machine", peer()).put("state", state))),
        )

        /** Opens the terminal of a thread on the relayed machine, as its screen does. */
        fun openPeerTerminal(test: TestScope): TerminalViewModel {
            connect()
            projects()
            fleet("online")
            bridge.rpcResponder = { rpc ->
                val open = JSONObject().put("terminalId", "t1").put("threadId", "thr-1").put("cwd", "/work").put("title", "Shell")
                    .put("cols", 80).put("rows", 24).put("status", "running").put("live", true)
                true to (if (rpc.method == "terminal_list") JSONObject().put("terminals", JSONArray().put(open)) else JSONObject()).toString()
            }
            val screen = CoroutineScope(test.backgroundScope.coroutineContext + UnconfinedTestDispatcher(test.testScheduler))
            val terminal = TerminalViewModel("$PEER::thr-1", client, screen, PEER)
            terminal.load()
            scope.runCurrent()
            assertEquals(1, terminalSubscriptions())
            terminalAttached()
            return terminal
        }

        fun terminalSubscriptions() = bridge.sentSubscriptions.count { it.topic == LiveGoatCoreClientDevSurfaces.TOPIC_SUBSCRIBE_TERMINAL }

        private fun terminalSubId() = checkNotNull(client.runtime.rpcCoordinator.subscriptionIdForScope(HUB, bridge.sentSubscriptions.last { it.topic == LiveGoatCoreClientDevSurfaces.TOPIC_SUBSCRIBE_TERMINAL }.scopeId))

        fun terminalFailed(code: String = "remote_unreachable", message: String = "Peer is offline or unreachable") =
            frame(JSONObject().put("type", "error").put("subId", terminalSubId()).put("code", code).put("message", message))

        /** The host's answer to a subscription: status, where it resumes, the output and then the grid. */
        fun terminalAttached() {
            fun part(type: String) = JSONObject().put("type", type).put("subId", terminalSubId()).put("terminalId", "t1").put("machine", peer())
            val cursor = JSONObject().put("epoch", 7L).put("position", 2L)
            frame(part("terminal_status").put("status", "running").put("live", true))
            frame(part("terminal_resume").put("cursor", cursor))
            frame(part("terminal_output").put("data", "$ ").put("cursor", cursor))
            frame(part("terminal_resized").put("cols", 80).put("rows", 24))
        }

        private fun peer() = JSONObject().put("nodeId", PEER).put("name", "Peer")

        suspend fun stop() = client.workspace.value.hosts.forEach { client.disconnectHost(it.id) }
    }

    private fun phoneTest(ids: List<String> = listOf(HUB), body: suspend TestScope.(Phone) -> Unit) = runTest {
        val phone = Phone(this, ids)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.stop()
        }
    }

    private fun pairedStore(ids: List<String>) = MemoryStore().apply {
        putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray(ids.map { id ->
                JSONObject().put("environmentId", id).put("label", "Host $id").put("nodeId", "node-$id")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$id").put("relays", JSONArray().put("wss://relay.example.test")).put("direct", JSONArray())
            }).toString(),
        )
    }

    private fun project(id: String) = JSONObject().put("id", id).put("title", "widgets").put("workspaceRoot", "/work/widgets")
        .put("repositoryIdentity", JSONObject().put("canonicalKey", "github.com/Acme/Widgets"))

    private fun pushUrl(machineId: String, vararg data: Pair<String, String>): String =
        checkNotNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("environmentId" to machineId) + data))

    // ---- New task helpers ----

    private class CatalogClient(
        initial: NewTaskCatalog,
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        val catalog = MutableStateFlow(initial)
        override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = catalog
    }

    private fun machine(phase: NewTaskConnectionPhase) =
        NewTaskEnvironment(HUB, "Studio", phase, canOperate = phase == NewTaskConnectionPhase.CONNECTED)

    private fun linkNavigator(url: String): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            for (name in listOf(GoatRouteName.NewTaskProject, GoatRouteName.Thread, GoatRouteName.AddProjectDestination)) register(name) {}
        }
        return GoatNavigator(GoatNavigationState(), registry).also { assertTrue(it.open(url)) }
    }

    @Composable
    private fun LinkScreen(navigator: GoatNavigator, client: CatalogClient) {
        val catalog by client.catalog.collectAsState()
        val route = navigator.stack.firstNotNullOf { it.route as? GoatRoute.NewTaskProject }
        CompositionLocalProvider(LocalGoatNavigator provides navigator) {
            if (catalog.attached) NewTaskProjectScreen(route, client, NewTaskFlowStore(), ThreadDraftStore())
        }
    }

    private fun offlineRuntime(): Pair<NewTaskRuntime, CatalogClient> {
        val client = CatalogClient(
            NewTaskCatalog(
                attached = true, hasConnections = true, environments = listOf(machine(NewTaskConnectionPhase.OFFLINE)),
                projects = listOf(NewTaskProject(HUB, "p1", "widgets", "/work/widgets")),
            ),
        )
        return NewTaskRuntime.of(app) to client
    }

    /** Sends on the main thread, as the draft screen does, while its looper keeps running. */
    private fun startSend(runtime: NewTaskRuntime, client: CatalogClient, id: String): Deferred<NewTaskStartOutcome> =
        CoroutineScope(Dispatchers.Main.immediate).async { runtime.controller(client).start(id, client.catalog.value.projects.single()) }

    private fun send(runtime: NewTaskRuntime, client: CatalogClient, id: String): NewTaskStartOutcome {
        val answer = startSend(runtime, client, id)
        awaitTrue("the send answers") { answer.isCompleted }
        return answer.getCompleted()
    }

    private fun attachment(uri: Uri) = ComposerAttachment("a1", uri.lastPathSegment!!, AttachmentKind.IMAGE, "2 B", uri.toString(), "image/png", 2L)

    private suspend fun upload(name: String, mime: String?): JSONObject {
        val client = LiveAttachmentUpload(
            { ByteArrayInputStream(byteArrayOf(1, 2, 3)) },
            { _, _, _ -> JSONObject().put("attachmentId", "a1").put("relativeUrl", "/api/attachments/upload/token") },
            { _, _, sentMime, bytes ->
                val type = if (sentMime == "image/png") "image" else "file"
                val body = JSONObject().put("type", type).put("id", "a1").put("name", name).put("mimeType", sentMime).put("sizeBytes", bytes.size)
                    .put("blob", JSONObject().put("path", "blobs/a1").put("sizeBytes", bytes.size))
                LiveAttachmentUpload.HttpResult(200, body.toString())
            },
        )
        return client.upload("env", "", ComposerAttachment("local", name, AttachmentKind.IMAGE, "3 B", "content://picker/1", mime, 3L))
    }

    private fun share(text: String, files: List<Uri>) {
        val intent = Intent(if (files.size > 1) Intent.ACTION_SEND_MULTIPLE else Intent.ACTION_SEND).apply {
            type = if (files.isEmpty()) "text/plain" else "image/png"
            putExtra(Intent.EXTRA_TEXT, text)
            files.singleOrNull()?.let { putExtra(Intent.EXTRA_STREAM, it) }
        }
        val routed = ShareIntentIntake.routeShareIntent(app, intent, activeThreadRef = null, threadKeyResolver = { _, id -> id }, draftStore = null)
        assertEquals(ShareIntentIntake.RouteDestination.NEW_TASK_SHEET, routed)
    }

    /** Bounded: copies run on a real background thread. */
    private fun awaitTrue(what: String, done: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!done() && System.nanoTime() < deadline) {
            idle(20)
            Thread.yield()
        }
        assertTrue(what, done())
    }

    /** Files of another app. Its permission ends when this app's process does. */
    internal class SharedFiles : ContentProvider() {
        private class Shared(val mime: String, val bytes: ByteArray, val gate: CountDownLatch?)

        override fun onCreate() = true
        override fun getType(uri: Uri): String? = files[uri.lastPathSegment]?.mime
        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
            val shared = files[uri.lastPathSegment]?.takeUnless { revoked } ?: throw SecurityException("no permission")
            shared.gate?.await(10, TimeUnit.SECONDS)
            val file = File.createTempFile("shared", null).apply { writeBytes(shared.bytes); deleteOnExit() }
            return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
        }
        override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?) =
            MatrixCursor(arrayOf("_display_name", "_size")).apply { addRow(arrayOf<Any>(uri.lastPathSegment!!, files[uri.lastPathSegment]?.bytes?.size ?: 0)) }
        override fun insert(uri: Uri, values: ContentValues?): Uri? = null
        override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
        override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?) = 0

        companion object {
            const val AUTHORITY = "gallery.test"
            private val files = ConcurrentHashMap<String, Shared>()
            @Volatile private var revoked = false

            /** A file with a [gate] cannot be read until it opens. */
            fun put(name: String, mime: String, bytes: ByteArray, gate: CountDownLatch? = null): Uri {
                files[name] = Shared(mime, bytes, gate)
                return Uri.parse("content://$AUTHORITY/$name")
            }

            fun revokeAll() { revoked = true }
            fun reset() { files.clear(); revoked = false }
        }
    }

    // ---- Screens ----

    private val clocks = mutableListOf<BroadcastFrameClock>()
    private var frameNanos = 0L

    /** Owns its frame clock: Compose's shared one goes stale when many Robolectric classes run in one JVM. */
    private fun render(dark: Boolean = true, content: @Composable () -> Unit): ComponentActivity {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val clock = BroadcastFrameClock().also(clocks::add)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        cleanups.addLast {
            activity.pause().stop().destroy()
            recomposer.cancel()
            scope.cancel()
            clocks -= clock
        }
        activity.get().setContentView(
            ComposeView(activity.get()).apply {
                setParentCompositionContext(recomposer)
                setContent { GoatNativeTheme(darkTheme = dark) { content() } }
            },
        )
        idle()
        return activity.get()
    }

    private fun bitmap(activity: ComponentActivity): Bitmap {
        nodes(activity)
        val root = activity.findViewById<View>(android.R.id.content)
        return Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888).also { root.draw(Canvas(it)) }
    }

    private fun viewsUnder(view: View): List<View> =
        listOf(view) + if (view is ViewGroup) (0 until view.childCount).flatMap { viewsUnder(view.getChildAt(it)) } else emptyList()

    private fun nodesIn(views: List<View>): List<SemanticsNode> {
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return views.filterIsInstance<RootForTest>().flatMap { root ->
            repeat(3) {
                root.measureAndLayoutForTest()
                idle(50)
            }
            walk(root.semanticsOwner.unmergedRootSemanticsNode)
        }
    }

    private fun nodes(activity: ComponentActivity) = nodesIn(viewsUnder(activity.findViewById(android.R.id.content)))

    /** Menus and dialogs draw in windows of their own. */
    private fun popupNodes(): List<SemanticsNode> {
        val global = ReflectionHelpers.callStaticMethod<Any>(Class.forName("android.view.WindowManagerGlobal"), "getInstance")
        return nodesIn(ReflectionHelpers.getField<List<View>>(global, "mViews").toList().flatMap(::viewsUnder))
    }

    private fun SemanticsNode.label(): String {
        fun own(node: SemanticsNode): List<String> = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        fun all(node: SemanticsNode): List<String> = own(node) + node.children.flatMap(::all)
        return all(this).joinToString(" ")
    }

    private fun texts(activity: ComponentActivity) = nodes(activity).flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }

    private fun allTexts() = popupNodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }

    private fun click(activity: ComponentActivity, label: String) {
        val found = nodes(activity).filter { it.config.getOrNull(SemanticsActions.OnClick) != null && label in it.label() }
        val node = found.minByOrNull { it.label().length } ?: throw AssertionError("no '$label' among " + texts(activity))
        node.config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }

    private fun openKeyboard(activity: ComponentActivity): InputConnection {
        val field = nodes(activity).last { it.config.getOrNull(SemanticsActions.SetText) != null }
        field.config.getOrNull(SemanticsActions.RequestFocus)?.action?.invoke()
        idle()
        val root = viewsUnder(activity.findViewById(android.R.id.content)).first { it is RootForTest }
        return checkNotNull(root.onCreateInputConnection(EditorInfo())) { "The search field has no input session" }
    }

    private fun editable(activity: ComponentActivity): String =
        nodes(activity).firstNotNullOf { it.config.getOrNull(SemanticsProperties.EditableText)?.text }

    private fun idle(ms: Long = 250) = repeat(FRAMES_PER_IDLE) {
        Snapshot.sendApplyNotifications()
        frameNanos += ms * 1_000_000L / FRAMES_PER_IDLE
        clocks.toList().forEach { it.sendFrame(frameNanos) }
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms / FRAMES_PER_IDLE))
    }

    private companion object {
        const val FRAMES_PER_IDLE = 4
        const val START_MS = 1_766_000_000_000L
        const val HUB = "hub"
        const val PEER = "peer"
    }
}
