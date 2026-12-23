package si.goat.mobile

import android.app.Application
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.res.Configuration
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.push.PlatformFirebaseTokenProvider
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.rpc.RoutedRpcParamsOutcome
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.adaptive.AdaptiveShortcutNavProjection
import si.goat.mobile.features.adaptive.palette.CommandPalette
import si.goat.mobile.features.adaptive.projectAdaptiveLauncherShortcutState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.LiveLibraryAndMemoryClients
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.voice.live.LiveV2AudioFormat
import si.goat.mobile.features.voice.live.LiveV2Offer
import si.goat.mobile.features.voice.live.LiveVoiceAudioBridge
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2Overlay
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2UiSnapshot
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerGitNotesMediaDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Beta .24 lane A8: push builds, the Notes entry, WebRTC-only live voice, a computer that removed this phone, manual pairing,
 * rotation while typing, and rewinding a thread on another computer. Every test uses only what the app had before the fixes,
 * so the class compiles on the base commit and fails there on behaviour.
 */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi", application = Application::class)
class Beta24PushNotesPairingRemoteBranchTest {
    private val screens = ArrayDeque<Beta22TestScreen>()
    private val previousLocale: Locale = Locale.getDefault()

    @After
    fun tearDown() {
        while (screens.isNotEmpty()) screens.removeLast().close()
        // Compose's shared dispatcher waits for work it queued here. Left behind, screens in the next class never update.
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
        MobileWireFfi.resetTestAdapter()
        Locale.setDefault(previousLocale)
    }

    // ---- AS-01: the manifest says what the build can do ----

    @Test
    fun theMessagingServiceIsOnlyThereWhenTheBuildLinksFirebase() {
        val app = RuntimeEnvironment.getApplication()
        val intent = Intent("com.google.firebase.MESSAGING_EVENT").setPackage(app.packageName)
        val services = app.packageManager.queryIntentServices(intent, 0).map { it.serviceInfo.name }
        val isLinked: Boolean = PlatformFirebaseTokenProvider.IS_FIREBASE_COMPILED
        assertEquals("services=$services", isLinked, services.isNotEmpty())
        val appId = app.resources.getIdentifier("google_app_id", "string", app.packageName)
        assertEquals("A build has a Firebase app exactly when it links the SDK", isLinked, appId != 0)
    }

    // ---- DM-01: Notes ----

    @Test
    fun thePaletteOffersNotesOnlyWhenAComputerServesThem() = phoneTest { phone ->
        phone.connect()
        assertTrue("Nothing else changes", "Add project" in paletteLabels(phone.client))
        assertFalse("No GOAT 2 computer serves notes", "Open notes" in paletteLabels(phone.client))
        assertTrue("Open notes" in paletteLabels(PreviewGoatCoreClient()))

        phone.hello(capabilities = listOf("launch_pages/2", "notes/1"))
        assertTrue("A computer that serves them brings the entry back", "Open notes" in paletteLabels(phone.client))
    }

    @Test
    fun aNotesLinkOpensAnExplanationInsteadOfAnEditorThatCannotSave() = phoneTest { phone ->
        phone.connect()
        for (route in listOf(GoatRoute.Notes, GoatRoute.Note(HUB, "plan.md"))) {
            val screen = destination(phone.client, route)
            screen.settleUntil { screen.has("Notes isn’t available") }
            assertFalse("$route: ${screen.texts()}", screen.has("Create note"))
            assertTrue("$route: ${screen.texts()}", screen.has("Notes isn’t available"))
        }
        assertTrue("Nothing asks the computer for notes", phone.bridge.sentRpcs.none { it.method.startsWith("notes.") })
        val served = destination(PreviewGoatCoreClient(), GoatRoute.Notes)
        served.settleUntil { served.has("Create note") }
        assertTrue(served.has("Create note"))
    }

    @Test
    fun anOpenNotesPageAppearsWhenTheComputerAnnouncesNotesAfterwards() = phoneTest { phone ->
        phone.openSocket()
        val screen = destination(phone.client, GoatRoute.Notes)
        assertFalse(screen.has("Create note"))
        phone.hello(capabilities = listOf("launch_pages/2", "notes/1"))
        screen.settleUntil { screen.has("Create note") }
        assertTrue("${screen.texts()}", screen.has("Create note"))
    }

    // ---- BO-06: live voice that needs WebRTC ----

    @Test
    fun aComputerThatOnlyOffersWebRtcSaysSoInThePersonsLanguage() = runTest {
        val voice = Voice(this, "codex_webrtc", "openai_webrtc")
        voice.start()
        assertEquals(LiveVoiceV2SessionState.ERROR, voice.holder.state.value.sessionState)
        assertTrue("No session is asked for", voice.paths.none { it.endsWith("/sessions") })

        assertTrue(overlayTexts(voice.holder.state.value).any { "WebRTC" in it && "ChatGPT" in it && "OpenAI" in it })
        RuntimeEnvironment.setQualifiers("+ko")
        assertTrue(overlayTexts(voice.holder.state.value).any { "WebRTC" in it && "컴퓨터" in it })
        RuntimeEnvironment.setQualifiers("+ja")
        assertTrue(overlayTexts(voice.holder.state.value).any { "WebRTC" in it && "コンピューター" in it })
        voice.holder.dispose()
    }

    @Test
    fun tryingAgainReadsWhatTheComputerOffersNow() = runTest {
        val voice = Voice(this, "openai_webrtc")
        voice.start()
        voice.transports = listOf("gemini_pcm")
        voice.holder.retry()
        runCurrent()
        assertEquals(2, voice.paths.count { it.endsWith("/capabilities") })
        assertTrue("The new key is used: ${voice.paths}", voice.paths.any { it.endsWith("/sessions") })
        voice.holder.dispose()
    }

    // ---- PL-02: the computer removed this phone ----

    @Test
    fun aComputerThatRemovedThisPhoneLeavesNothingBehind() = phoneTest(ids = listOf(HUB, OTHER)) { phone ->
        phone.connect()
        phone.frame(JSONObject().put("type", "card_changed").put("card", JSONObject().put("id", "thr-1").put("title", "Secret plan").put("status", "idle").put("updatedAt", "2026-12-21T12:00:01Z")))
        advanceTimeBy(1_000L)
        runCurrent()
        assertTrue(phone.client.workspace.value.threads.any { it.title == "Secret plan" })
        val thread = "$HUB::thr-1"
        phone.client.runtime.threadFlows[thread] = MutableStateFlow(phone.client.runtime.defaultThreadSnapshot(thread).copy(title = "Secret plan"))
        phone.bridge.outbox += NativeOutboxEntryRecord("outbox-mine", "crq-mine", HUB, "thr-1", "{}", OutboxStatus.QUEUED)
        phone.bridge.outbox += NativeOutboxEntryRecord("outbox-other", "crq-other", OTHER, "thr-2", "{}", OutboxStatus.QUEUED)
        val drafts = ThreadDraftStore.forProcess()
        drafts.mutate(thread) { it.copy(draftText = "Unsent") }
        drafts.mutate("$OTHER::thr-2") { it.copy(draftText = "Keep") }

        phone.close(phone.lastSocket(), 4401, "unlisted")
        advanceTimeBy(1_000L)
        runCurrent()

        assertEquals(listOf("outbox-other"), phone.bridge.outbox.map { it.entryId })
        assertNull("Its open thread is gone", phone.client.runtime.threadFlows[thread])
        assertTrue(phone.client.workspace.value.threads.none { it.title == "Secret plan" })
        assertEquals("Keep", drafts.get("$OTHER::thr-2").draftText)
        val row = phone.client.workspace.value.hosts.single { it.id == HUB }
        assertTrue("The row stays and says why", row.authExpired)
        assertTrue(phone.client.workspace.value.connectionState is CoreConnectionState.AuthExpired)
        val launcher = projectAdaptiveLauncherShortcutState(AdaptiveShortcutNavProjection(null, true, true), phone.client.workspace.value)
        assertEquals("The launcher drops its thread titles too", setOf(OTHER), launcher.knownEnvironmentIds)
    }

    @Test
    fun aComputerThatIsOnlyRestartingKeepsItsData() = phoneTest { phone ->
        for (reason in listOf(null, "unregistered")) {
            phone.connect()
            phone.bridge.outbox.clear()
            phone.bridge.outbox += NativeOutboxEntryRecord("outbox-1", "crq-1", HUB, "thr-1", "{}", OutboxStatus.QUEUED)
            phone.close(phone.lastSocket(), 4401, reason)
            assertEquals("reason=$reason", listOf("outbox-1"), phone.bridge.outbox.map { it.entryId })
            advanceTimeBy(6_000L)
            runCurrent()
        }
    }

    // ---- PL-04: Address and Code ----

    @Test
    fun advancedPairingOnlyHasTheLinkField() {
        val host = object : PairingHost {
            override val connections = MutableStateFlow(PairingConnectionsSnapshot(loaded = true))
        }
        val screen = screen { PairingRouteScreen(host, PenChannel.DEV, PairingRouteParams(), isFormSheet = true, onClose = {}) }
        screen.click("Advanced")
        assertTrue("${screen.texts()}", screen.has("Pair with link"))
        for (gone in listOf("Enter address manually", "Address", "Code", "Connect")) assertFalse(gone, screen.has(gone))
        assertTrue(screen.texts().none { "GOAT 1" in it })
    }

    // ---- AP-10: rotating, unfolding, resizing, dark mode and text size ----

    @Test
    @Config(application = GoatNativeApplication::class)
    fun aConfigurationChangeKeepsTheActivityAndWhatWasTyped() {
        val app = RuntimeEnvironment.getApplication()
        val controller = Robolectric.buildActivity(MainActivity::class.java, Intent(app, MainActivity::class.java).putExtra("si.goat.mobile.DEMO", true)).setup()
        try {
            val changes = mapOf<String, Configuration.() -> Unit>(
                "rotate" to { orientation = Configuration.ORIENTATION_LANDSCAPE; screenWidthDp = 891; screenHeightDp = 411 },
                "unfold" to { smallestScreenWidthDp = 700; screenWidthDp = 700; screenHeightDp = 840 },
                "dark" to { uiMode = (uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or Configuration.UI_MODE_NIGHT_YES },
                "text size" to { fontScale = 1.3f },
                "display size" to { densityDpi = 400 },
            )
            for ((name, change) in changes) {
                val before = controller.get()
                controller.configurationChange(Configuration(before.resources.configuration).apply(change))
                assertSame(name, before, controller.get())
            }
        } finally {
            controller.pause().stop().destroy()
        }
    }

    @Test
    @Config(sdk = [32])
    fun aChosenLanguageDoesNotFreezeTheRestOfTheConfiguration() {
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences(si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore.PREFS_NAME, 0).edit()
            .putString(si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore.KEY_LOCALE, "ko").commit()
        var override: Configuration? = null
        val base = object : ContextWrapper(app) {
            override fun createConfigurationContext(overrideConfiguration: Configuration): Context {
                override = overrideConfiguration
                return super.createConfigurationContext(overrideConfiguration)
            }
        }
        val wrapped = MainActivity.wrapLegacyLocaleContext(base, 32)
        assertEquals("ko", wrapped.resources.configuration.locales[0].language)
        // Android puts these values over every later configuration of the activity, so only the language may be set.
        val fixed = checkNotNull(override)
        assertEquals("ko", fixed.locales[0].language)
        assertEquals(Configuration.ORIENTATION_UNDEFINED, fixed.orientation)
        assertEquals(Configuration.UI_MODE_NIGHT_UNDEFINED, fixed.uiMode and Configuration.UI_MODE_NIGHT_MASK)
        assertEquals(Configuration.SMALLEST_SCREEN_WIDTH_DP_UNDEFINED, fixed.smallestScreenWidthDp)
        assertEquals(0f, fixed.fontScale)
    }

    @Test
    @Config(sdk = [32], application = GoatNativeApplication::class)
    fun aConfigurationChangeKeepsTheChosenLanguageForDatesAndNumbers() {
        val app = RuntimeEnvironment.getApplication()
        app.getSharedPreferences(si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore.PREFS_NAME, 0).edit()
            .putString(si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore.KEY_LOCALE, "ko").commit()
        val controller = Robolectric.buildActivity(MainActivity::class.java, Intent(app, MainActivity::class.java).putExtra("si.goat.mobile.DEMO", true)).setup()
        try {
            assertEquals("ko", Locale.getDefault().language)
            Locale.setDefault(Locale.US) // What Android does with every configuration change.
            controller.configurationChange(Configuration(controller.get().resources.configuration).apply { fontScale = 1.3f })
            assertEquals("ko", Locale.getDefault().language)

            Locale.setDefault(Locale.US)
            app.onConfigurationChanged(Configuration(app.resources.configuration))
            assertEquals("Also while no activity is there", "ko", Locale.getDefault().language)
        } finally {
            controller.pause().stop().destroy()
        }
    }

    // ---- PR #7061: rewinding a thread on another computer ----

    private fun prepare(method: String, params: JSONObject, announces: Boolean?, cid: String? = "crq-1"): RoutedRpcParamsOutcome {
        val flags = announces?.let { MobileWireFfi.parseRemoteGateFlagsJson("""{"type":"host_status","remoteConversationBranching":$it}""") }
        return MobileWireFfi.prepareRoutedRpcParams(method, params.put("threadId", "thr-1"), PEER, "Studio", HUB_UUID, cid, flags)
    }

    private fun restore(dryRun: Boolean) = JSONObject().put("checkpointId", "turn:1").put("dryRun", dryRun)

    @Test
    fun branchingReachesAnotherComputerOnlyWhenTheHostAnnouncesIt() {
        val frames = listOf("rewind_branch" to { JSONObject().put("targetRunId", "run-1") }, "switch_branch" to { JSONObject().put("targetRunId", "run-1") }, "checkpoint_restore" to { restore(true) })
        for ((method, params) in frames) {
            val sent = prepare(method, params(), announces = true)
            assertTrue("$method: $sent", sent is RoutedRpcParamsOutcome.Allowed)
            val machine = (sent as RoutedRpcParamsOutcome.Allowed).wireParams.getJSONObject("machine")
            assertEquals(PEER, machine.getString("nodeId"))
            assertEquals("Studio", machine.getString("name"))
            for (closed in listOf(false, null)) {
                val refused = prepare(method, params(), announces = closed)
                assertEquals("$method announces=$closed", "remote_unsupported", (refused as RoutedRpcParamsOutcome.Rejected).code)
            }
        }
    }

    @Test
    fun undoingARestoreAndApplyingOneAloneStayOnTheDesktop() {
        for (announces in listOf(true, false, null)) {
            val redo = prepare("checkpoint_redo", JSONObject().put("redoId", "a".repeat(40)), announces)
            assertEquals("redo announces=$announces", "local_ui_only", (redo as RoutedRpcParamsOutcome.Rejected).code)
            val apply = prepare("checkpoint_restore", restore(false), announces)
            assertEquals("apply announces=$announces", "local_ui_only", (apply as RoutedRpcParamsOutcome.Rejected).code)
        }
    }

    @Test
    fun theHostStatusOfAConnectedComputerOpensAndClosesRemoteRewind() = phoneTest(ids = listOf(HUB_UUID)) { phone ->
        phone.connect()
        phone.bridge.rpcResponder = { true to "{}" }
        suspend fun rewind() = phone.client.runtime.performCanonicalRpc(
            HUB_UUID, "rewind_branch",
            JSONObject().put("threadId", "thr-1").put("targetRunId", "run-1").put("machine", JSONObject().put("nodeId", PEER).put("name", "Studio")), "crq-1",
        )
        fun sent() = phone.bridge.sentRpcs.filter { it.method == "rewind_branch" }

        assertTrue("Unknown is no", rewind() is CoreValueResult.Failure)
        phone.frame(JSONObject().put("type", "host_status").put("remoteConversationBranching", true).put("machine", JSONObject().put("nodeId", PEER).put("name", "Studio")))
        assertTrue("What another computer said does not count", rewind() is CoreValueResult.Failure)
        assertTrue(sent().isEmpty())

        phone.frame(JSONObject().put("type", "host_status").put("remoteConversationBranching", true))
        assertTrue(rewind() is CoreValueResult.Success)
        assertEquals(PEER, JSONObject(sent().single().paramsJson).getJSONObject("machine").getString("nodeId"))
        phone.client.runtime.performCanonicalRpc(HUB_UUID, "git_status", JSONObject().put("cwd", "/r").put("machine", JSONObject().put("nodeId", PEER).put("name", "Studio")), "crq-2")
        assertTrue("Other remote calls work as before", phone.bridge.sentRpcs.any { it.method == "git_status" })

        phone.frame(JSONObject().put("type", "host_status"))
        assertTrue("The host went back to an older version", rewind() is CoreValueResult.Failure)
        assertEquals(1, sent().size)
    }

    @Test
    fun aRestorePreviewOfAnotherComputersThreadGoesThroughItsHost() = phoneTest(ids = listOf(HUB_UUID)) { phone ->
        phone.connect()
        phone.frame(JSONObject().put("type", "fleet_summary").put("subId", "fleet").put("seq", 1).put("machines", JSONArray().put(
            JSONObject().put("machine", JSONObject().put("nodeId", PEER).put("name", "Studio")).put("state", "online"),
        )))
        phone.bridge.rpcResponder = { true to """{"type":"checkpoint_restore","answer":{"status":"planned"}}""" }
        val penHttp = LivePenHttp(
            channel = PenChannel.DEV, hostFor = { null }, identityFor = { error("No request goes over HTTP") }, socketFor = { null },
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), execute = { _, _ -> JSONObject() },
        )
        val library = LiveLibraryAndMemoryClients(phone.client.runtime, LiveRichContentHost(phone.client.runtime, penHttp))
        fun sent() = phone.bridge.sentRpcs.filter { it.method.startsWith("checkpoint_") }

        assertTrue(library.checkpointRestore(PEER, "thr-1", "turn:1", dryRun = true) is CoreValueResult.Failure)
        phone.frame(JSONObject().put("type", "host_status").put("remoteConversationBranching", true))
        assertTrue(library.checkpointRestore(PEER, "thr-1", "turn:1", dryRun = false, expectedPlanHash = "a".repeat(64)) is CoreValueResult.Failure)
        assertTrue(library.checkpointRedo(PEER, "thr-1", "a".repeat(40)) is CoreValueResult.Failure)
        assertTrue("Nothing left the phone: ${sent()}", sent().isEmpty())

        val preview = library.checkpointRestore(PEER, "thr-1", "turn:1", dryRun = true)
        assertTrue("$preview", preview is CoreValueResult.Success)
        assertEquals(PEER, JSONObject(sent().single().paramsJson).getJSONObject("machine").getString("nodeId"))
        assertNull("The frame has no clientRequestId", sent().single().clientRequestId)
    }

    // ---- harness ----

    private fun screen(content: @Composable () -> Unit) = Beta22TestScreen { GoatNativeTheme(content = content) }.also { screens += it; it.settle() }

    private fun destination(client: GoatCoreClient, route: GoatRoute): Beta22TestScreen {
        val registry = GoatDestinationRegistry().apply { registerGitNotesMediaDestinations(client) }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        return screen { CompositionLocalProvider(LocalGoatNavigator provides navigator) { registry.Content(route) } }
    }

    private fun paletteLabels(client: GoatCoreClient): List<String> {
        val registry = GoatDestinationRegistry().apply { GoatRouteName.entries.forEach { register(it) {} } }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        ShadowDialog.reset()
        val screen = screen { CommandPalette(navigator, client, onNewTask = {}, onCopyThreadReference = null, onClose = {}) }
        repeat(3) { screen.settle() }
        val owners = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) owners += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        ShadowDialog.getShownDialogs().filter { it.isShowing }.mapNotNull { it.window?.decorView }.forEach(::walk)
        val labels = owners.flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false).flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
        }
        screens.remove(screen)
        screen.close()
        return labels
    }

    private fun overlayTexts(snapshot: LiveVoiceV2UiSnapshot): List<String> = screen {
        LiveVoiceV2Overlay(snapshot, {}, {}, {}, {}, {}, {}, { _, _ -> }, {})
    }.texts()

    private class MemoryStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private class Voice(private val test: TestScope, vararg offered: String) {
        var transports = offered.toList()
        val paths = mutableListOf<String>()
        private val audio = object : LiveVoiceAudioBridge {
            override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean = true
            override fun configurePlayback(sampleRateHz: Int) = Unit
            override fun setCaptureMuted(muted: Boolean) = Unit
            override fun stopCapture() = Unit
            override fun playAudioChunk(pcm16Bytes: ByteArray) = Unit
            override fun cutPlayback() = Unit
            override fun releaseAll() = Unit
        }
        private val http = object : LiveVoiceHttpTransport {
            override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
                paths += path
                if (!path.endsWith("/capabilities")) return LiveVoiceHttpResponse(500, "{}".toByteArray())
                val answer = JSONObject().put("canType", true).put("canSaveSummary", false).put("workScopes", JSONArray().put("thread"))
                    .put("playbackFeedback", true).put("observations", JSONArray()).put("transports", JSONArray(transports)).put("providers", JSONArray())
                return LiveVoiceHttpResponse(200, answer.toString().toByteArray())
            }
        }
        private val noSocket = object : LiveVoiceWebSocketTransport {
            override suspend fun connect(path: String): LiveVoiceWebSocketConnection = error("No session was started")
        }
        val holder = LiveVoiceV2StateHolder(
            wireClient = LiveVoiceV2WireClient(http = http, webSocket = noSocket), byokStore = LiveVoiceV2ByokStore(MemoryStore()), audioBridge = audio, scope = test.backgroundScope,
        )

        fun start() {
            holder.start("thread:thr-1", LiveV2Offer.LocalStt(LiveV2AudioFormat.PCM16, 24_000))
            test.runCurrent()
        }
    }

    private class Phone(private val scope: TestScope, private val ids: List<String>) {
        val bridge = FakeNativeClientBridge()
        private var revision = 0L
        private val store = MemoryStore().apply {
            putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, JSONArray(ids.map { id ->
                JSONObject().put("environmentId", id).put("label", "Host $id").put("nodeId", "node-$id").put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                    .put("deviceId", "dev-$id").put("relays", JSONArray().put("wss://relay.example.test")).put("direct", JSONArray())
            }).toString())
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store, ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler),
            clockMs = { 1_770_000_000_000L + scope.testScheduler.currentTime },
        )

        fun lastSocket(id: String = ids.first()) = bridge.openedManagedSockets.last { it.first == id }.second.socketId

        private fun state(socketId: String, connected: Boolean, code: Int? = null) {
            revision += 1L
            bridge.emitChange(NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ids.first(), socketId = socketId, connected = connected,
                attachmentEpoch = if (connected) revision else 0L, closeCode = code, revision = revision,
            ))
            scope.runCurrent()
        }

        fun connect() {
            openSocket()
            hello(listOf("launch_pages/2"))
        }

        /** Connected, before the computer said what it can do. */
        fun openSocket() = state(lastSocket(), connected = true)

        fun hello(capabilities: List<String>) =
            frame(JSONObject().put("type", "phone_hello").put("environmentId", ids.first()).put("label", "Mac").put("capabilities", JSONArray(capabilities)))

        fun close(socketId: String, code: Int, refusal: String?) {
            bridge.emitCloseDetail(ids.first(), socketId, code, "", refusal)
            state(socketId, connected = false, code = code)
        }

        fun frame(json: JSONObject) {
            bridge.emitInboundFrame(ids.first(), lastSocket(), json.toString())
            scope.runCurrent()
        }
    }

    private fun phoneTest(ids: List<String> = listOf(HUB), body: suspend TestScope.(Phone) -> Unit) = runTest {
        val phone = Phone(this, ids)
        runCurrent()
        try {
            body(phone)
        } finally {
            while (screens.isNotEmpty()) screens.removeLast().close()
            phone.client.workspace.value.hosts.forEach { phone.client.disconnectHost(it.id) }
        }
    }

    private companion object {
        const val HUB = "env-mac"
        const val OTHER = "env-other"
        const val HUB_UUID = "11111111-2222-3333-4444-555555555555"
        const val PEER = "99999999-8888-7777-6666-555555555555"
    }
}
