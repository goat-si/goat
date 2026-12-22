package si.goat.mobile

import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.AnnotatedString
import java.time.Duration
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.*
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.*
import si.goat.mobile.features.settings.machines.*
import si.goat.mobile.features.settings.memory.*
import si.goat.mobile.features.settings.pages.*
import si.goat.mobile.features.settings.projectoverview.*
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Beta .21 lane A4: Dreaming provider access (P1-68), project actions, folder, icon and members (P1-72, P2-47),
 * computer use readiness on a machine (P2-80) and the beta builds row (P2-82).
 */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h4000dp-mdpi")
class Beta21DreamingProjectsMachinesAboutTest {

    private lateinit var originalLocale: Locale
    private var openUi: Ui? = null

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
    }

    @After
    fun tearDown() {
        openUi?.close()
        LiveSettingsSuiteRuntimeBindings.liveViewHttp = null
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        Locale.setDefault(originalLocale)
    }

    // ---- Harness ----

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    /**
     * Renders with its own recomposer. Compose's default one is a process singleton bound to the first Robolectric
     * test's looper, so a later test would draw one frame and then never recompose.
     */
    private class Ui(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frameClock = BroadcastFrameClock()
        private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
        private val recomposer = Recomposer(uiContext)
        private val recomposeJob = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) {
            recomposer.runRecomposeAndApplyChanges()
        }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            frameNanos += 50_000_000L
            frameClock.sendFrame(frameNanos)
            composeRoots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        /** Loads hop through real IO threads, so poll with a bound instead of assuming one idle pass is enough. */
        fun await(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!ready()) {
                if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${texts()}")
                Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
                settle()
            }
        }

        private fun nodes(): List<SemanticsNode> =
            composeRoots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

        private fun composeRoots(): List<ViewRootForTest> = buildList {
            fun walk(v: android.view.View) {
                if (v is ViewRootForTest) add(v)
                if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            // Dialogs live in their own windows, so walk every root.
            android.view.inspector.WindowInspector.getGlobalWindowViews().forEach(::walk)
        }

        private fun textsOf(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                listOfNotNull(node.config.getOrNull(SemanticsProperties.EditableText)?.text) +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun texts(): List<String> = nodes().flatMap(::textsOf)

        fun has(text: String): Boolean = texts().any { it.contains(text) }

        private fun clickable(label: String) = nodes().filter { node ->
            textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null
        }

        fun canClick(label: String): Boolean = clickable(label).isNotEmpty()

        /** The state of the switch named [label], or null when it is missing or carries no toggle. */
        fun switchState(label: String): Boolean? = nodes().lastOrNull { node ->
            textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.ToggleableState) != null
        }?.config?.getOrNull(SemanticsProperties.ToggleableState)?.let { it == ToggleableState.On }

        fun isEnabled(label: String): Boolean = clickable(label).lastOrNull()
            ?.config?.getOrNull(SemanticsProperties.Disabled) == null

        fun type(fieldDescription: String, text: String) {
            val field = nodes().lastOrNull { node ->
                node.config.getOrNull(SemanticsActions.SetText) != null && textsOf(node).any { it == fieldDescription }
            } ?: throw AssertionError("No field '$fieldDescription' in ${texts()}")
            field.config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
            settle()
        }

        fun click(label: String) {
            val target = clickable(label).lastOrNull() ?: throw AssertionError("No clickable '$label' in ${texts()}")
            target.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }

        fun close() {
            view.disposeComposition()
            shadowOf(Looper.getMainLooper()).idle()
            recomposer.cancel()
            recomposeJob.cancel()
            controller.pause().stop().destroy()
        }
    }

    private class FakeHostRpc(
        private val answer: (method: String, params: JSONObject) -> CoreValueResult<String>,
    ) : LiveViewHostRpc {
        val calls = mutableListOf<Triple<String?, String, JSONObject>>()

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            calls += Triple(environmentId, method, JSONObject(params.toString()))
            return answer(method, params)
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private class Live(
        val bridge: FakeNativeClientBridge,
        val viewModel: SettingsSuiteViewModel,
        val socketId: String,
    ) {
        fun emit(json: String) = bridge.emitInboundFrame(ENV, socketId, json)

        fun sent(method: String): List<JSONObject> =
            bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }
    }

    private fun TestScope.attachLive(): Live {
        val bridge = FakeNativeClientBridge()
        val context = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-dev-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        bridge.rpcResponder = { true to "{}" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            applicationContext = context,
            penHttpExecute = { _, _ -> JSONObject().put("status", 404).put("body", "{}").put("bytesWritten", 2L) },
        )
        runCurrent()
        val viewModel = SettingsSuiteViewModelHolder().forClient(client, context)
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        val live = Live(bridge, viewModel, socketId)
        live.emit(
            """{"type":"phone_hello","environmentId":"$ENV","label":"Mac Studio","phoneId":"phone-local-01",
                "hello":{"protocolVersion":2,"hostVersion":"2.4.1","capabilities":[]},
                "scopes":["orchestration:read","orchestration:operate","settings:write"]}""",
        )
        runCurrent()
        return live
    }

    private fun render(content: @Composable () -> Unit): Ui {
        openUi?.close()
        return Ui(content).also { openUi = it }
    }

    private fun renderPage(live: Live, route: SettingsRoute): Ui =
        render { SettingsSubScreen(viewModel = live.viewModel, route = route, actions = SettingsActions({ true }, {}, {})) }

    private fun JSONArray.strings(): List<String> = (0 until length()).map(::getString)

    // ---- P1-68: Dreaming provider access ----

    @Test
    fun p168_personSeesAndRevokesDreamingAccessFromConfigure() = runTest {
        val live = attachLive()
        live.emit("""{"type":"settings","settings":{"memoryEnabled":true,"memoryDreamAuthorizedProviders":["codex","claudeAgent"]}}""")
        live.emit("""{"type":"providers","providers":[{"instanceId":"codex","models":[{"id":"gpt-5","name":"GPT-5"}]}]}""")
        live.viewModel.selectMemoryV2Tab(SettingsMemoryV2Tab.CONFIGURE)
        val ui = renderPage(live, SettingsRoute.MEMORY)

        ui.await("the provider access section") { ui.has("Provider access") }
        assertEquals("codex holds a grant", true, ui.switchState(PROVIDER_NAME))

        ui.click(PROVIDER_NAME)
        ui.await("the revoke to be sent") { live.sent("update_settings").isNotEmpty() }
        val patch = live.sent("update_settings").single()
        assertEquals(listOf("!*", "claudeAgent"), patch.getJSONArray("memoryDreamAuthorizedProviders").strings())
        assertFalse("A phone never names another machine", patch.has("machine"))
        assertEquals("Only consent changes", setOf("memoryDreamAuthorizedProviders"), patch.keys().asSequence().toSet())

        // The host confirmed the revoke but has not pushed its next settings frame yet.
        ui.await("the confirmed state") { !live.viewModel.uiState.value.isMutating }
        assertEquals("A confirmed revoke must not spring back", false, ui.switchState(PROVIDER_NAME))
        assertEquals(true, ui.switchState("claudeAgent"))
    }

    @Test
    fun p168_refusedRevokeSpringsBackAndSaysWhy() = runTest {
        val live = attachLive()
        live.emit("""{"type":"settings","settings":{"memoryEnabled":true}}""")
        live.emit("""{"type":"providers","providers":[{"instanceId":"codex","models":[{"id":"gpt-5","name":"GPT-5"}]}]}""")
        live.viewModel.selectMemoryV2Tab(SettingsMemoryV2Tab.CONFIGURE)
        val ui = renderPage(live, SettingsRoute.MEMORY)
        ui.await("the provider") { ui.switchState(PROVIDER_NAME) != null }
        assertEquals("With nothing saved the host lets every connected provider in", true, ui.switchState(PROVIDER_NAME))

        live.bridge.rpcResponder = { rpc -> if (rpc.method == "update_settings") false to "settings are locked" else true to "{}" }
        ui.click(PROVIDER_NAME)
        ui.await("the refusal") { !live.viewModel.uiState.value.isMutating && live.sent("update_settings").isNotEmpty() }
        assertEquals(listOf("!codex"), live.sent("update_settings").single().getJSONArray("memoryDreamAuthorizedProviders").strings())
        assertEquals("The host still allows it, so the switch says so", true, ui.switchState(PROVIDER_NAME))
        assertTrue(live.viewModel.uiState.value.actionErrorMessage.orEmpty().isNotBlank())
    }

    @Test
    fun p168_consentRulesMatchTheHost() {
        fun allowed(vararg entries: String) = MemoryDreamConsent.isAllowed(entries.toList(), "codex")
        assertTrue("Nothing saved allows every connected provider", allowed())
        assertFalse("A plain list allows only its members", allowed("claudeAgent"))
        assertFalse("An opt-out wins over a grant", allowed("codex", "!codex"))
        assertTrue("An opt-out of someone else changes nothing here", allowed("!claudeAgent"))
        assertFalse(allowed("!*"))
        assertTrue(allowed("!*", "codex"))

        val last = MemoryDreamConsent.withAccess(listOf("codex"), "codex", allowed = false)
        assertEquals("Revoking the last grant must not fall back to everyone", listOf("!*"), last)
        assertFalse(MemoryDreamConsent.isAllowed(last, "codex"))
        assertEquals(listOf("!*", "codex"), MemoryDreamConsent.withAccess(last, "codex", allowed = true))
        assertEquals(emptyList<String>(), MemoryDreamConsent.withAccess(listOf("!codex"), "codex", allowed = true))
        val reopened = MemoryDreamConsent.withAccess(listOf("claudeAgent", "!codex"), "codex", allowed = true)
        assertTrue("Allowing one provider must not turn the others off", MemoryDreamConsent.isAllowed(reopened, "gemini"))

        val rows = MemoryDreamConsent.rows(
            listOf("!*", "gone"),
            listOf(SettingsProviderAccount("codex", "Codex", "", signedIn = true)),
        )
        assertEquals(listOf("codex", "gone"), rows.map { it.instanceId })
        assertEquals("A removed provider can be turned off but not on", listOf(true, false), rows.map { it.canAuthorize })
        assertEquals(listOf(false, true), rows.map { it.allowed })
    }

    @Test
    fun p168_patchSendsAnEmptyListAndUnreportedSettingsStayUnknown() {
        val patch = SettingsMemoryV2ConfigPatch(memoryDreamAuthorizedProviders = emptyList())
        assertFalse(patch.isEmpty())
        assertEquals("""{"memoryDreamAuthorizedProviders":[]}""", patch.toFlatUpdateSettingsJson().toString())
        assertNull(SettingsMemoryV2Parsers.parseConfigFromHostSettings(null, null).dreamAuthorizedProviders)
        assertEquals(emptyList<String>(), SettingsMemoryV2Parsers.parseConfigFromHostSettings(JSONObject(), null).dreamAuthorizedProviders)
        val ui = render { MemoryDreamProviderAccessSection(entries = null, ready = emptyList(), enabled = true, onChange = {}) }
        assertTrue(ui.texts().toString(), ui.has("Provider access settings are unavailable."))
    }

    // ---- P1-72 & P2-47: project actions, folder, icon, members ----

    private val projectFrame = """{"type":"projects","subId":"s","projects":[{
        "id":"p1","title":"goat","workspaceRoot":"/work/goat","repositoryActionsEnabled":true,
        "projectIcon":{"kind":"monogram","text":"GT","color":"teal"},
        "scripts":[{"id":"setup","name":"Setup","command":"pnpm install","icon":"configure","runOnWorktreeCreate":true,"async":false},
                   {"id":"dev","name":"Dev server","command":"pnpm dev","icon":"play","runOnWorktreeCreate":false,"previewUrl":"http://localhost:3000"}],
        "memberRoots":[{"id":"goat","path":"/work/goat","label":"goat","isGit":true,"primary":true},
                       {"id":"docs","path":"/work/docs","label":"docs","isGit":true,"primary":false,
                        "secrets":{"env":[{"key":"DOCS_TOKEN","reference":"op://Private/docs/token"}]}}],
        "secrets":{"env":[{"key":"DATABASE_URL","reference":"op://Private/db/url"}]}}]}"""

    private fun openProject(live: Live, frame: String = projectFrame): Ui {
        live.emit(frame)
        live.viewModel.setScope(SettingsScope(selectedProjectKey = "p1"))
        val ui = renderPage(live, SettingsRoute.PROJECT_OVERVIEW)
        ui.await("the project overview") { ui.has("Checkouts") }
        live.emit(frame)
        ui.settle()
        return ui
    }

    @Test
    fun p172_projectOverviewShowsScriptsFolderIconMembersAndSecretNames() = runTest {
        val live = attachLive()
        val ui = openProject(live)

        ui.await("the project's scripts") { ui.has("Dev server") }
        assertTrue(ui.texts().toString(), ui.has("pnpm install"))
        assertTrue("Inherited actions can be toggled", ui.switchState("Inherited actions") == true)
        assertTrue(ui.has("Workspace folder") && ui.has("Project icon"))
        assertTrue("Member folder is listed", ui.has("/work/docs"))
        assertTrue("Secret names are listed", ui.has("DATABASE_URL"))
        assertFalse("A secret reference is never shown", ui.has("op://"))
    }

    /** Answers the last `update_project` with a refusal as it arrives over the wire. */
    private fun refuseEdit(live: Live, code: String, message: String) {
        live.bridge.emitChange(
            NativeClientChange(
                revision = 9L, kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = ENV,
                requestId = live.bridge.sentRpcs.last { it.method == "update_project" }.requestId, method = "update_project",
                ok = false, errorCodeText = code, errorMessage = message,
            ),
        )
    }

    @Test
    fun p172_editingAScriptMovesTheRoleAndKeepsWhatTheEditorDoesNotShow() = runTest {
        val live = attachLive()
        val frame = projectFrame.replace(""""previewUrl":"http://localhost:3000"""", """"previewUrl":"http://localhost:3000","futureField":7""")
        val ui = openProject(live, frame)
        ui.await("the scripts") { ui.canClick("Edit script Dev server") }

        ui.click("Edit script Dev server")
        ui.type("Script command", "pnpm dev --host")
        ui.click("Run on worktree create")
        assertTrue(ui.texts().toString(), ui.has("Saving moves worktree setup from “Setup” to this script."))
        ui.click("Save script")
        ui.await("the edit") { live.sent("update_project").isNotEmpty() }

        val sent = live.sent("update_project").single()
        assertEquals("p1", sent.getString("projectId"))
        assertEquals("Only the script list changes", setOf("projectId", "scripts"), sent.keys().asSequence().toSet())
        val (setup, dev) = sent.getJSONArray("scripts").let { it.getJSONObject(0) to it.getJSONObject(1) }
        assertEquals("setup" to false, setup.getString("id") to setup.getBoolean("runOnWorktreeCreate"))
        assertFalse("Waiting belongs to the setup role", setup.has("async"))
        assertEquals("pnpm dev --host", dev.getString("command"))
        assertTrue(dev.getBoolean("runOnWorktreeCreate"))
        assertEquals("http://localhost:3000", dev.getString("previewUrl"))
        assertEquals("A field this build does not know survives", 7, dev.getInt("futureField"))
        ui.await("the editor to close") { !ui.canClick("Save script") }
    }

    @Test
    fun p172_addingAndRemovingScriptsSendsTheWholeListAfterAConfirmation() = runTest {
        val live = attachLive()
        val ui = openProject(live)
        ui.await("the scripts") { ui.canClick("Add script") }

        ui.click("Add script")
        ui.click("Save script")
        assertTrue("An unnamed script is not sent", ui.has("Enter a script name.") && live.sent("update_project").isEmpty())
        ui.type("Script name", "Setup")
        ui.type("Script command", "make")
        ui.click("Save script")
        ui.await("the new script") { live.sent("update_project").isNotEmpty() }
        val ids = live.sent("update_project").single().getJSONArray("scripts").let { list -> List(list.length()) { list.getJSONObject(it).getString("id") } }
        assertEquals("The taken id gets a number", listOf("setup", "dev", "setup-2"), ids)

        ui.await("the saved list") { ui.canClick("Remove script Dev server") }
        ui.click("Remove script Dev server")
        assertEquals("Nothing is removed before the person confirms", 1, live.sent("update_project").size)
        ui.click("Remove")
        ui.await("the removal") { live.sent("update_project").size == 2 }
        val left = live.sent("update_project").last().getJSONArray("scripts")
        assertTrue((0 until left.length()).none { left.getJSONObject(it).getString("id") == "dev" })
    }

    @Test
    fun p172_failedSaveKeepsTheDraftAndAPermissionRefusalTurnsScriptsReadOnly() = runTest {
        val live = attachLive()
        val ui = openProject(live)
        ui.await("the scripts") { ui.canClick("Add script") }
        live.bridge.rpcResponder = null
        ui.click("Edit script Dev server")
        ui.type("Script command", "pnpm start")
        ui.click("Save script")
        assertFalse("One edit at a time", ui.isEnabled("Save script"))
        assertFalse("Another script cannot replace an open draft", ui.isEnabled("Edit script Setup"))
        refuseEdit(live, "failed_precondition", "disk is full")
        ui.await("the host's reason") { ui.has("disk is full") }
        assertTrue("The draft survives a failed save", ui.canClick("Save script") && ui.has("pnpm start"))

        ui.click("Save script")
        refuseEdit(live, "permission_denied", "this command is not allowed on a phone connection")
        ui.await("the read-only notice") { ui.has("This connection cannot change environment settings.") }
        assertFalse(ui.canClick("Add script") || ui.canClick("Remove script Dev server"))
        assertFalse("An open editor cannot send what the host refused", ui.isEnabled("Save script"))
        assertTrue("The switch needs no settings permission", ui.isEnabled("Inherited actions"))
    }

    @Test
    fun p172_inheritedActionsComeFromTheCheckoutFileAndCanBeTurnedOff() = runTest {
        val live = attachLive()
        val row = """{"id":"p1","title":"goat","workspaceRoot":"/work/goat","repositoryActionsEnabled":%s,"scripts":[]}"""
        live.bridge.rpcResponder = { rpc ->
            val params = JSONObject(rpc.paramsJson)
            when {
                rpc.method == "update_project" -> true to """{"project":${row.format(params.getBoolean("repositoryActionsEnabled"))}}"""
                rpc.method == "workspace_read_file" && params.getString("relativePath") == "goat.json" ->
                    true to """{"workspaceFile":{"relativePath":"goat.json","exists":false,"contents":""}}"""
                rpc.method == "workspace_read_file" -> true to JSONObject().put(
                    "workspaceFile",
                    JSONObject().put("exists", true).put("contents", """{"scripts":[{"name":"Bootstrap","command":"./setup.sh","runOnWorktreeCreate":true}]}"""),
                ).toString()
                else -> true to "{}"
            }
        }
        val ui = openProject(live, """{"type":"projects","subId":"s","projects":[${row.format(true)}]}""")

        ui.await("the declared action") { ui.has("Bootstrap") }
        assertTrue(ui.texts().toString(), ui.has("From t3.json in this checkout") && ui.has("Worktree setup"))
        assertFalse("A repository file is not edited from the phone", ui.canClick("Edit script Bootstrap"))
        val read = live.sent("workspace_read_file").first()
        assertEquals("/work/goat", read.getString("cwd"))
        assertTrue(read.getBoolean("allowMissing"))

        ui.click("Inherited actions")
        ui.await("the switch to turn off") { ui.switchState("Inherited actions") == false }
        assertFalse(live.sent("update_project").single().getBoolean("repositoryActionsEnabled"))
        assertTrue(ui.has("Inherited actions are turned off for this project.") && !ui.has("Bootstrap"))
    }

    @Test
    fun p172_repositoryFileStatesAreToldApart() {
        fun parse(file: JSONObject) = RepositoryActions.parseFile("goat.json", JSONObject().put("workspaceFile", file).toString())
        assertNull("An absent file lets the older name be tried", parse(JSONObject().put("exists", false)))
        assertEquals(RepositoryActions.Invalid("goat.json"), parse(JSONObject().put("contents", "{broken")))
        assertEquals(RepositoryActions.Invalid("goat.json"), parse(JSONObject().put("contents", """{"scripts":[{"name":"x"}]}""")))
        assertEquals("Half a file is not trusted", RepositoryActions.Invalid("goat.json"), parse(JSONObject().put("contents", "{}").put("truncated", true)))
        assertEquals(RepositoryActions.Declared("goat.json", emptyList()), parse(JSONObject().put("contents", "{}")))
        assertEquals(RepositoryActions.Unreadable, RepositoryActions.parseFile("goat.json", "{}"))
        // The host runs a file with comments and trailing commas, so the page must not call it ignored.
        val lenient = """{ // setup
            "scripts": [{"name":"Dev, }","command":"open http://x /* kept */",},], /* end */ }"""
        val declared = parse(JSONObject().put("contents", lenient)) as RepositoryActions.Declared
        assertEquals(listOf("Dev, }" to "open http://x /* kept */"), declared.scripts.map { it.name to it.command })
        assertEquals("The host refuses unquoted names", RepositoryActions.Invalid("goat.json"), parse(JSONObject().put("contents", "{scripts:[]}")))
    }

    @Test
    fun p247_folderIconAndMembersAreSavedOnTheHost() = runTest {
        val live = attachLive()
        val ui = openProject(live)
        ui.await("the folder") { ui.canClick("Change folder") }

        ui.click("Change folder")
        ui.type("Workspace folder path", "work/new")
        ui.click("Save folder")
        assertTrue(ui.has("Enter a full folder path, such as ~/Projects/app.") && live.sent("update_project").isEmpty())
        ui.type("Workspace folder path", "/work/new")
        ui.click("Save folder")
        ui.await("the move") { live.sent("update_project").size == 1 }
        val move = live.sent("update_project").last()
        assertEquals("/work/new", move.getString("workspaceRoot"))
        val moved = move.getJSONArray("memberRoots")
        assertEquals("The primary member is the project's folder", "/work/new", moved.getJSONObject(0).getString("path"))
        assertEquals("/work/docs", moved.getJSONObject(1).getString("path"))
        assertTrue("The host refuses isGit on input", !moved.getJSONObject(1).has("isGit"))
        assertEquals("A member keeps its own secrets", "DOCS_TOKEN", moved.getJSONObject(1).getJSONObject("secrets").getJSONArray("env").getJSONObject(0).getString("key"))

        ui.await("the icon editor") { ui.isEnabled("Customize") }
        ui.click("Customize")
        ui.click("Symbol")
        ui.click("Database")
        ui.click("Save icon")
        ui.await("the icon") { live.sent("update_project").size == 2 }
        val icon = live.sent("update_project").last().getJSONObject("projectIcon")
        assertEquals(listOf("lucide", "database", "teal"), listOf("kind", "name", "color").map(icon::getString))
        ui.await("the icon editor to close") { ui.canClick("Reset") }
        ui.click("Reset")
        ui.await("the reset") { live.sent("update_project").size == 3 }
        assertTrue(live.sent("update_project").last().isNull("projectIcon"))

        ui.await("the members") { ui.canClick("Add folder") && ui.isEnabled("Add folder") }
        ui.click("Add folder")
        ui.type("Workspace folder path", "/work/docs")
        ui.click("Add folder")
        assertTrue(ui.has("That folder is already in this project."))
        ui.type("Workspace folder path", "~/work/api")
        ui.click("Add folder")
        ui.await("the new member") { live.sent("update_project").size == 4 }
        val members = live.sent("update_project").last().getJSONArray("memberRoots")
        assertEquals(listOf("/work/goat", "/work/docs", "~/work/api"), List(members.length()) { members.getJSONObject(it).getString("path") })

        ui.await("the remove button") { ui.canClick("Remove folder /work/docs") }
        ui.click("Remove folder /work/docs")
        assertTrue(ui.has("Scripts and secret variables set only for this folder are removed."))
        assertEquals("Nothing is removed before the person confirms", 4, live.sent("update_project").size)
        ui.click("Remove")
        ui.await("the removal") { live.sent("update_project").size == 5 }
        assertEquals("Its own folder alone is an ordinary project", 0, live.sent("update_project").last().getJSONArray("memberRoots").length())
    }

    @Test
    fun p247_secretReferencesStayOutOfPrintedState() {
        val project = ProjectDetailsCodec.parseFrame(JSONObject(projectFrame))!!.single()
        assertEquals(listOf("DATABASE_URL", "DOCS_TOKEN"), project.allSecretNames)
        assertFalse(project.toString(), project.toString().contains("op://"))
        assertTrue("The reference still goes back to the host", project.members[1].toInputJson().toString().contains("docs"))
        assertNull("Another machine's list is not this machine's", ProjectDetailsCodec.parseFrame(JSONObject(projectFrame).put("machine", JSONObject().put("nodeId", "n"))))
    }

    @Test
    fun p172_draftsOnTwoMachinesDoNotTouchEachOther() = runTest {
        val rpc = FakeHostRpc { _, _ -> CoreValueResult.Success("{}") }
        val details = ProjectDetailsViewModel(rpc)
        val studio = ProjectRef("studio", "p1")
        val mini = ProjectRef("mini", "p1")
        details.follow(setOf("studio", "mini"))
        listOf("studio", "mini").forEach { HostLiveFeatureFrameBus.dispatch(it, JSONObject(projectFrame)) }
        shadowOf(Looper.getMainLooper()).idle()
        details.openEditor(studio, details.uiState.value.projects.getValue(studio).scripts[1])
        details.openEditor(mini, null)
        details.updateDraft(mini, ProjectScriptDraft(name = "Half typed"))
        details.saveScript(studio)
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals("studio", rpc.calls.single { it.second == "update_project" }.first)
        assertNull("The saved editor closes", details.uiState.value.editors[studio])
        assertEquals("Half typed", details.uiState.value.editors[mini]?.draft?.name)
        details.follow(emptySet())
    }

    @Test
    fun p247_iconRules() {
        assertEquals("GT", ProjectIcons.suggestedMonogram("goat tools"))
        assertEquals(R.string.settings_project_icon_err_monogram_long, ProjectIcons.problem(ProjectIconValue.Monogram("ABC", "blue")))
        assertEquals(R.string.settings_project_icon_err_monogram_start, ProjectIcons.problem(ProjectIconValue.Monogram("-a", "blue")))
        assertNull(ProjectIcons.problem(ProjectIconValue.Monogram("고트", "blue")))
        assertEquals(R.string.settings_project_icon_err_emoji_empty, ProjectIcons.problem(ProjectIconValue.Emoji(" ")))
    }

    @Test
    fun p172_controlsFollowThePhonesPermissions() {
        val machine = SettingsEnvironment("e", "Studio", SettingsEnvironmentKind.GOAT2, settingsWrite = true, canOperateRoutines = true)
        val state = ProjectDetailsUiState()
        assertTrue(state.access(machine).canEditScripts)
        assertFalse("Scripts need settings:write too", state.access(machine.copy(settingsWrite = false)).canEditScripts)
        assertTrue(state.access(machine.copy(settingsWrite = false)).canOperate)
        assertFalse("Settings alone is not enough", state.access(machine.copy(canOperateRoutines = false)).canEditScripts)
        assertFalse(state.access(machine.copy(connected = false)).canOperate)
        assertFalse(state.access(null).canOperate)
    }

    // ---- P2-80: computer use readiness ----

    private fun connectedMachine(client: PreviewGoatCoreClient): String =
        (runBlocking { client.settingsSuite.loadSnapshot() } as M4CResult.Success).value.environments.first { it.connected }.id

    private fun openMachine(rpc: LiveViewHostRpc): Pair<String, Ui> {
        val preview = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by preview, LiveViewHostRpc by rpc {}
        val envId = connectedMachine(preview)
        val ui = render { SettingsEnvironmentDetailScreen(envId, client, SettingsActions({ true }, {}, {})) }
        ui.await("the machine page") { ui.has("Host controls") }
        return envId to ui
    }

    @Test
    fun p280_machineDetailShowsComputerUseReadinessFromTheHost() {
        val rpc = FakeHostRpc { method, _ ->
            if (method == "computer_use_permissions") {
                CoreValueResult.Success(
                    """{"computerUsePermissions":{"platform":"macos","state":"permission_missing","accessibility":"granted",
                        "screenRecording":"missing","nextStep":"Allow Screen Recording for GOAT Computer Use.","checkedAt":1,"enabled":true}}""",
                )
            } else {
                CoreValueResult.Failure("unexpected $method")
            }
        }
        val (envId, ui) = openMachine(rpc)

        ui.await("the readiness answer") { ui.has("Computer use needs permissions on this host.") }
        val call = rpc.calls.single { it.second == "computer_use_permissions" }
        assertEquals(envId, call.first)
        assertFalse("Another machine's answer is desktop-only", call.third.has("machine"))
        assertTrue(ui.has("Accessibility") && ui.has("Screen recording") && ui.has("Allowed apps"))
        assertTrue(ui.has("Ready") && ui.has("Needs attention"))
        assertTrue(ui.has("Allow Screen Recording for GOAT Computer Use."))
    }

    @Test
    fun p280_aFailedOrEmptyAnswerNeverReadsAsReady() {
        var answer: CoreValueResult<String> = CoreValueResult.Failure("offline", isUnavailable = true)
        val rpc = FakeHostRpc { _, _ -> answer }
        val (_, ui) = openMachine(rpc)
        ui.await("the failure") { ui.has("Could not check computer use readiness.") }
        assertFalse(ui.has("Computer use is ready on this host."))

        answer = CoreValueResult.Success("{}")
        ui.click("Refresh computer use readiness")
        ui.await("the empty answer") { ui.has("This host does not report computer use readiness.") }

        answer = CoreValueResult.Success("""{"computerUsePermissions":{"platform":"macos","state":"ready","accessibility":"granted","screenRecording":"granted","nextStep":null}}""")
        ui.click("Refresh computer use readiness")
        ui.await("the ready answer") { ui.has("Computer use is ready on this host.") }
    }

    @Test
    fun p280_readinessStatesComeFromTheContract() {
        fun parse(fields: String) = ComputerUseReadinessCodec.parse("""{"computerUsePermissions":{$fields}}""")!!
        assertEquals(R.string.settings_cua_off, parse(""""state":"ready","enabled":false""").summary)
        assertEquals(R.string.settings_cua_helper, parse(""""state":"helper_unreachable"""").summary)
        assertEquals("A state this build does not know is not ready", R.string.settings_cua_attention, parse(""""state":"brand_new"""").summary)
        assertTrue(
            "An unknown grant is never shown as granted",
            parse(""""platform":"macos","state":"ready","accessibility":"unknown"""").checks.all { it.status == ComputerUseCheckStatus.UNKNOWN },
        )
        val linux = parse(""""platform":"linux","state":"driver_unavailable","linuxSession":{"session":"ready","atspi":"action_needed","capture":"waiting","input":"limited"}""")
        assertEquals(
            listOf(ComputerUseCheckStatus.READY, ComputerUseCheckStatus.ATTENTION, ComputerUseCheckStatus.WAITING, ComputerUseCheckStatus.LIMITED),
            linux.checks.map { it.status },
        )
    }

    @Test
    fun p280_relayedMachineIsNeverAsked() {
        val rpc = FakeHostRpc { method, _ -> CoreValueResult.Failure("unexpected $method") }
        val preview = PreviewGoatCoreClient()
        val envId = connectedMachine(preview)
        val client = object : GoatCoreClient by preview, LiveViewHostRpc by rpc {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = MutableStateFlow(
                NewTaskCatalog(
                    attached = true, hasConnections = true, hasLoadedProjects = true,
                    environments = listOf(
                        NewTaskEnvironment(envId, "GPU Box", NewTaskConnectionPhase.CONNECTED, fleet = NewTaskFleetMachine(ENV, NewTaskFleetStatus.ONLINE)),
                    ),
                ),
            )
        }
        val ui = render { SettingsEnvironmentDetailScreen(envId, client, SettingsActions({ true }, {}, {})) }
        ui.await("the machine page") { ui.has("Host controls") }
        assertFalse(ui.has("Refresh computer use readiness"))
        assertTrue(rpc.calls.none { it.second == "computer_use_permissions" })
    }

    // ---- P2-82: beta builds ----

    @Test
    fun p282_onlyTheProductionAppOpensTheBetaPage() {
        val snapshot = (runBlocking { PreviewGoatCoreClient().settingsSuite.loadSnapshot() } as M4CResult.Success).value
        fun row(applicationId: String) = about(snapshot, applicationId).sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Action>().firstOrNull { it.label == "Check beta builds" }
        listOf("si.goat.goat2.native", "si.goat.goat2.mobile.dev", "si.goat.mobile").forEach { assertNull(it, row(it)) }

        val opened = mutableListOf<SettingsTarget>()
        val beta = row("si.goat.goat2.mobile")!!
        Locale.setDefault(Locale.KOREA)
        RuntimeEnvironment.setQualifiers("+ko")
        val viewModel = SettingsSuiteViewModel(PreviewGoatCoreClient().settingsSuite)
        val ui = render { SettingsControlRowBridge(beta, "App", viewModel, SettingsActions({ true }, opened::add, {})) }
        ui.click("베타 빌드 확인")
        assertEquals(listOf<SettingsTarget>(SettingsTarget.Url("https://appdistribution.firebase.dev/i/b6f930a2e01c9f53")), opened)
    }

    private companion object {
        const val PROVIDER_NAME = "Codex"
        const val ENV = "env-b21-a4"
    }
}
