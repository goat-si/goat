package si.goat.mobile

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.compose.runtime.CompositionLocalProvider
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.Random
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskBranchScreen
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskDraftScreen
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskFlow
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskModelPickerScreen
import si.goat.mobile.features.threads.newtask.NewTaskRuntime
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.NewTaskThreadSettingsScreen
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence
import si.goat.mobile.features.threads.newtask.newTaskPendingDraftTitle
import si.goat.mobile.features.threads.newtask.newTaskSendGate
import si.goat.mobile.features.threads.newtask.pastedImageAttachments
import si.goat.mobile.features.threads.newtask.registerNewTaskDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Android Beta .25 lane A1: what New Task and New project send. The live client gets the frames a computer sends and the
 * tests read the requests that leave the phone. The fake computer refuses what the host refuses.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h1600dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta25newtask"])
class Beta25NewTaskTest {
    private val mainDispatcher = UnconfinedTestDispatcher()
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + mainDispatcher)

    @Before
    fun setUp() {
        Dispatchers.setMain(mainDispatcher)
        NewTaskRuntime(context, scope)
    }

    @After
    fun tearDown() {
        scope.cancel()
        Dispatchers.resetMain()
    }

    private inner class Phone(val store: NewTaskFlowStore = NewTaskFlowStore()) {
        val refs = mutableListOf(ref("main", current = true), ref("origin/feature", remote = true))
        var github: JSONObject? = github("jun")
        var publishAnswer: Pair<Boolean, String> = true to """{"publishRepository":{"repository":{"provider":"github","url":"https://github.com/jun/my-app"}}}"""
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { answer(it.environmentId, it.method, JSONObject(it.paramsJson)) } }
        val live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = mainDispatcher, applicationContext = context)
        val controller = NewTaskDraftController(live, store, scope)
        val flow = NewTaskFlow(store, controller)

        /** The computers that are signed in to GitHub. */
        @Volatile var gitHubOn = setOf(HUB)

        /** What the relayed Studio offers. */
        var studio = listOf(CLAUDE)

        init {
            connect(HUB, "Hub Mac")
            providers(CODEX, CLAUDE, OPENCODE)
            projects(null)
        }

        /** crates/goat2-host-core/src/core/commands/execute_10_16.rs and goat2-host-projects/src/projects/frames.rs. */
        private fun answer(environment: String, method: String, params: JSONObject): Pair<Boolean, String> {
            val gitWrite = method in setOf("git_checkout_branch", "git_create_branch", "publish_repository")
            if (gitWrite && !params.has("threadId") && !params.has("cwdOnlyIntent")) return refuse("Git writes require a thread or explicit cwd-only intent.")
            return when (method) {
                "start_thread" -> true to """{"threadId":"thr-new"}"""
                "list_refs" -> true to JSONObject().put("listRefs", JSONObject().put("refs", JSONArray(refs.filter { params.optString("query") in it.getString("name") }))).toString()
                "git_checkout_branch" -> true to JSONObject().put("gitCheckoutBranch", JSONObject().put("branch", params.getString("branch").removePrefix("origin/")).put("commitSha", "abc")).toString()
                "git_create_branch" -> {
                    if (refs.any { it.getString("name") == params.getString("branch") }) return refuse("Branch already exists.")
                    refs.forEach { it.put("current", false) }
                    refs += ref(params.getString("branch"), current = true)
                    true to JSONObject().put("gitCreateBranch", JSONObject().put("branch", params.getString("branch")).put("checkedOut", true).put("commitSha", "abc")).toString()
                }
                "forge_providers" -> true to JSONObject().put("forgeProviders", JSONArray(listOfNotNull(github.takeIf { environment in gitHubOn }))).toString()
                "list_desktop_apps" -> true to """{"desktopApps":{"apps":[{"name":"Notes [beta]","bundleId":"com.apple.Notes"}]}}"""
                "browse_directory" -> true to """{"directoryBrowse":{"parentPath":"/home/jun","entries":[]}}"""
                "create_project" -> when {
                    params.has("workspaceRoot") -> true to """{"projectCreated":{"id":"p-new","title":"x","workspaceRoot":"${params.getString("workspaceRoot")}"}}"""
                    params.has("createWorkspaceRootIfMissing") -> refuse("A project started from its title takes only a title.")
                    else -> true to """{"projectCreated":{"id":"p-new","title":"My App","workspaceRoot":"/home/jun/.goat2/projects/my-app"}}"""
                }
                "publish_repository" -> publishAnswer
                "get_machine_new_thread_options" -> true to JSONObject().put(
                    "machineNewThreadOptions",
                    JSONObject().put("projects", JSONArray().put(JSONObject().put("id", "goat").put("title", "goat").put("workspaceRoot", "/studio/goat"))).put("providers", JSONArray(studio)),
                ).toString()
                else -> true to "{}"
            }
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

        fun providers(vararg list: JSONObject) = frame(JSONObject().put("type", "providers").put("subId", "pr").put("providers", JSONArray(list.toList())))

        fun projects(model: JSONObject?) = frame(
            JSONObject().put("type", "projects").put("subId", "p").put(
                "projects",
                JSONArray().put(JSONObject().put("id", "goat").put("title", "goat").put("workspaceRoot", "/work/goat").put("isGitRepo", true).put("defaultModelSelection", model ?: JSONObject.NULL)),
            ),
        )

        val project: NewTaskProject get() = live.newTaskCatalog.value.project(NewTaskProjectRef(HUB, "goat"))!!

        fun open() = controller.ensureLoaded("r1", project)

        fun draft() = store.get("r1")

        fun model(id: String): ComposerModelOption = draft().availableModels.first { it.id == id }

        /** Chooses [id] and then what [picks] does, as the model picker commits it. */
        fun pick(id: String, picks: ModelPickerState.(ComposerModelOption) -> ModelPickerState = { this }) {
            val option = model(id)
            val open = ModelPickerState.open(draft().selection ?: ComposerSelection())
            controller.setSelection("r1", open.chooseModel(option).picks(option).draft)
        }

        fun gate() = newTaskSendGate(draft(), project, live.newTaskCatalog.value)

        suspend fun start(): NewTaskStartOutcome {
            controller.setText("r1", "Fix it")
            return controller.start("r1", project)
        }

        suspend fun send(): JSONObject {
            val outcome = start()
            assertTrue("not started: $outcome", outcome is NewTaskStartOutcome.Started)
            return sent("start_thread").last()
        }

        fun sent(method: String): List<JSONObject> = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }
    }

    private fun JSONObject.options(): Map<String, Any> {
        val list = getJSONObject("modelSelection").optJSONArray("options") ?: return emptyMap()
        return (0 until list.length()).associate { list.getJSONObject(it).getString("id") to list.getJSONObject(it).get("value") }
    }

    private fun Phone.screen(route: GoatRoute?, content: @androidx.compose.runtime.Composable (GoatNavigator) -> Unit): Beta25TestScreen {
        val registry = GoatDestinationRegistry().apply { registerNewTaskDestinations(live, ThreadDraftStore()); register(GoatRouteName.Thread) {} }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Draft(DRAFT)))
        route?.let(navigator::navigate)
        this@Beta25NewTaskTest.navigator = navigator
        return Beta25TestScreen { GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { content(navigator) } } }
    }

    private lateinit var navigator: GoatNavigator

    private fun Beta25TestScreen.use(block: Beta25TestScreen.() -> Unit) = try { block() } finally { close() }

    // ---- D1-NEW-04, N-01, FR-11: the options a new task is started with ----

    @Test
    fun d1New04_everyProviderGetsTheEffortUnderItsOwnName() = runBlocking<Unit> {
        for ((id, option) in listOf("opus" to "effort", "gpt-6.3-astra" to "reasoningEffort", "big-pickle" to "variant")) {
            val phone = Phone()
            phone.open()
            phone.pick(id) { chooseEffort("High", it) }
            assertEquals(id, mapOf<String, Any>(option to "high"), phone.send().options().filterKeys { it in setOf("effort", "reasoningEffort", "variant") })
        }
    }

    @Test
    fun d1New04_speedAndPersistentAreSent() = runBlocking<Unit> {
        val claude = Phone()
        claude.open()
        claude.pick("opus") { chooseMode("Fast") }
        assertEquals(true, claude.send().options()["fastMode"])

        val codex = Phone()
        codex.open()
        codex.pick("gpt-6.3-astra") { chooseMode("Fast") }
        assertEquals("fast", codex.send().options()["serviceTier"])

        val persistent = Phone()
        persistent.open()
        persistent.pick("gpt-6.3-astra") { togglePersistent(it) }
        assertEquals(true, persistent.send().options()["persistenceMode"])
    }

    @Test
    fun fr11_thinkingAndUltracodeAreSetInNewTaskSettingsAndSent() {
        val phone = Phone()
        phone.open()
        phone.pick("opus")
        phone.screen(GoatRoute.NewTaskThreadSettings) { NewTaskThreadSettingsScreen(phone.flow) }.use {
            assertTrue("${texts()}", has("Thinking") && has("Ultracode"))
            click("Thinking")
            click("Ultracode")
        }
        val options = runBlocking { phone.send().options() }
        assertEquals(false to true, options["thinking"] to options["ultracode"])
    }

    @Test
    fun d1New04_theOptionsComeBackWithASavedDraft() = runBlocking<Unit> {
        val prefs = context.getSharedPreferences("b25-a1-drafts", Context.MODE_PRIVATE)
        val phone = Phone(NewTaskFlowStore(SharedPreferencesNewTaskDraftPersistence(prefs)))
        phone.open()
        phone.pick("opus") { chooseEffort("High", it).chooseMode("Fast") }
        phone.controller.setSelection("r1", phone.draft().selection!!.let { it.copy(optionSelections = it.optionSelections + mapOf("thinking" to ComposerOptionValue.Flag(false), "contextWindow" to ComposerOptionValue.Text("1m"))) })
        phone.controller.setText("r1", "Later")

        val restarted = Phone(NewTaskFlowStore(SharedPreferencesNewTaskDraftPersistence(prefs)))
        restarted.open()
        val options = restarted.send().options()
        assertEquals(mapOf<String, Any>("effort" to "high", "fastMode" to true, "thinking" to false, "contextWindow" to "1m"), options)
    }

    @Test
    fun d1New04_theProjectsOwnModelKeepsItsOptions() = runBlocking<Unit> {
        val phone = Phone()
        phone.projects(selection("claude", "opus", "effort" to "high", "thinking" to false))
        phone.open()
        assertEquals(mapOf<String, Any>("effort" to "high", "thinking" to false), phone.send().options())
    }

    // ---- D1-NEW-11, FR-13: a provider that cannot run ----

    @Test
    fun fr13_theDefaultSkipsAModelWhoseProviderCannotRun() = runBlocking<Unit> {
        for (blocked in listOf(signedOut(CLAUDE), notInstalled(CLAUDE))) {
            val first = Phone()
            first.providers(blocked, CODEX)
            first.open()
            assertEquals("the first listed model", "gpt-6.3-astra", first.draft().selection?.modelId)

            val project = Phone()
            project.projects(selection("claude", "opus"))
            project.providers(CODEX, blocked)
            project.open()
            assertEquals("the project's model", "gpt-6.3-astra", project.send().getJSONObject("modelSelection").getString("model"))
        }
    }

    @Test
    fun fr13_noModelIsPreselectedWhenNoProviderCanRun() = runBlocking<Unit> {
        val phone = Phone()
        phone.providers(signedOut(CODEX), notInstalled(CLAUDE))
        phone.open()
        assertNull(phone.draft().selection)
        assertFalse(phone.gate().allowed)
        assertFalse(phone.start() is NewTaskStartOutcome.Started)
        assertEquals(0, phone.sent("start_thread").size)
    }

    @Test
    fun fr13_aChosenModelWhoseProviderSignedOutIsNotSentUntilItIsBack() = runBlocking<Unit> {
        val phone = Phone()
        phone.open()
        phone.pick("opus")
        assertTrue(phone.gate().allowed)
        phone.providers(CODEX, signedOut(CLAUDE))
        phone.open()
        assertEquals("the choice is not swapped silently", "opus", phone.draft().selection?.modelId)
        assertFalse(phone.gate().allowed)
        assertFalse(phone.start() is NewTaskStartOutcome.Started)
        assertEquals(0, phone.sent("start_thread").size)
        phone.controller.consumeStartResult("r1")
        phone.providers(CODEX, CLAUDE)
        phone.open()
        assertTrue("signed in again while the draft is open", phone.gate().allowed)
        assertEquals("opus", phone.send().getJSONObject("modelSelection").getString("model"))
    }

    /** goat2-host-engines auth.rs:871 publishes the row without models while it checks a new sign-in, and a disabled one is not listed. */
    @Test
    fun fr13_aChosenModelIsNeverSwappedWhileItsProviderIsCheckedOrTurnedOff() = runBlocking<Unit> {
        for (gone in listOf(JSONObject(CLAUDE.toString()).apply { getJSONObject("probe").put("models", JSONArray()) }, CLAUDE.put("enabled", false))) {
            val phone = Phone()
            phone.open()
            phone.pick("opus")
            phone.providers(CODEX, gone)
            phone.open()
            assertEquals("opus", phone.draft().selection?.modelId)
            assertFalse(phone.gate().allowed)
            assertFalse(phone.start() is NewTaskStartOutcome.Started)
            assertEquals(0, phone.sent("start_thread").size)
            phone.controller.consumeStartResult("r1")
            phone.providers(CODEX, CLAUDE)
            phone.open()
            assertEquals("opus", phone.send().getJSONObject("modelSelection").getString("model"))
        }
    }

    @Test
    fun fr13_anOpenDraftFollowsTheSignInByItself() {
        val phone = Phone()
        phone.open()
        phone.pick("opus")
        phone.controller.setText("r1", "Fix it")
        phone.screen(null) { NewTaskDraftScreen(DRAFT, phone.live, phone.flow) }.use {
            phone.providers(CODEX, CLAUDE.put("enabled", false))
            settle()
            assertTrue("${texts()}", has("opus is not offered by the computer right now. Choose another model or try again later."))
            phone.providers(CODEX, CLAUDE)
            settle()
            assertFalse("${texts()}", has("opus is not offered by the computer right now. Choose another model or try again later."))
            assertTrue(phone.gate().allowed)
        }
    }

    @Test
    fun fr13_aRelayedMachinesDraftFollowsTheSignInThere() {
        val phone = Phone().apply { studio = listOf(signedOut(CLAUDE), CODEX) }
        phone.frame(
            JSONObject().put("type", "fleet_summary").put("subId", "f").put("seq", 1).put("alertCount", 0).put(
                "machines",
                JSONArray().put(JSONObject().put("nodeId", HUB).put("name", "Hub Mac").put("state", "online").put("self", true))
                    .put(JSONObject().put("nodeId", STUDIO).put("name", "Studio").put("state", "online")),
            ),
        )
        runBlocking { phone.live.openNewTaskFleetMachine(HUB, STUDIO) }
        val there = phone.live.newTaskCatalog.value.project(NewTaskProjectRef(STUDIO, "goat"))!!
        phone.controller.ensureLoaded("r1", there)
        phone.controller.setText("r1", "Fix it")
        phone.controller.setSelection("r1", ComposerSelection("opus", "Opus", providerInstanceId = "claude"))
        phone.screen(null) { NewTaskDraftScreen(DRAFT.copy(environmentId = STUDIO), phone.live, phone.flow) }.use {
            assertTrue("${texts()}", settleUntil { has("Sign in to Claude on the computer") })
            phone.studio = listOf(CLAUDE, CODEX)
            assertTrue("${texts()}", settleUntil { !has("Sign in to Claude on the computer") })
        }
    }

    @Test
    fun d1New04_pickingAModelDoesNotChooseASpeedForThePerson() {
        val phone = Phone()
        phone.providers(CLAUDE, CODEX)
        phone.open()
        phone.screen(GoatRoute.NewTaskModelPicker) { NewTaskModelPickerScreen(phone.flow) }.use {
            click("Codex")
            click("gpt-6.3-astra")
        }
        val sent = runBlocking { phone.send() }
        assertEquals("gpt-6.3-astra", sent.getJSONObject("modelSelection").getString("model"))
        assertFalse("the computer's own tier is replaced: ${sent.options()}", "serviceTier" in sent.options())
    }

    @Test
    fun fr13_theDraftSaysWhyItCannotBeSent() {
        val phone = Phone()
        phone.open()
        phone.pick("opus")
        phone.controller.setText("r1", "Fix it")
        phone.screen(null) { NewTaskDraftScreen(DRAFT, phone.live, phone.flow) }.use {
            assertFalse("${texts()}", has("Sign in to Claude on the computer"))
            phone.providers(CODEX, signedOut(CLAUDE))
            settle()
            assertTrue("${texts()}", has("Sign in to Claude on the computer"))
        }
    }

    // ---- RP-09: a new project with its GitHub repository ----

    private fun newProject(phone: Phone, verify: Beta25TestScreen.() -> Unit) =
        phone.screen(GoatRoute.AddProjectNew()) { nav -> nav.topRoute?.let { route -> registryOf(nav).Content(route) } }.use(verify)

    private fun registryOf(navigator: GoatNavigator): GoatDestinationRegistry = navigator.registry

    @Test
    fun rp09_aNewProjectIsPublishedToGitHub() {
        val phone = Phone()
        newProject(phone) {
            settleUntil { has("Publish to GitHub") }
            assertTrue("${texts()}", has("Publish to GitHub"))
            click("Publish to GitHub")
            type("My App", "Project title")
            click("Add project")
            assertTrue("${texts()}", settleUntil { phone.sent("publish_repository").isNotEmpty() && navigator.topRoute is GoatRoute.Thread })
        }
        val created = phone.sent("create_project").single()
        assertEquals("the computer makes the folder with Git and a first commit only for a bare title", setOf("title"), created.keys().asSequence().toSet() - WIRE_KEYS)
        val published = phone.sent("publish_repository").single()
        assertEquals("/home/jun/.goat2/projects/my-app", published.getString("cwd"))
        assertEquals("jun/my-app" to "jun", published.getString("repository") to published.getString("expectedAccount"))
        assertEquals("github" to "private", published.getString("provider") to published.getString("visibility"))
        assertEquals("project", published.getString("cwdOnlyIntent"))
    }

    @Test
    fun rp09_aFailedPublishSaysSoAndKeepsTheProject() {
        val phone = Phone().apply { publishAnswer = refuse("") }
        newProject(phone) {
            settleUntil { has("Publish to GitHub") }
            click("Publish to GitHub")
            type("My App", "Project title")
            click("Add project")
            assertTrue("${texts()}", settleUntil { has("The project was created, but publishing to GitHub did not finish") })
            // The computer gave no words, so the plain refusal shows; the method name stays in the log (copy audit 2026-12-26).
            assertTrue("${texts()}", texts().any { "The host couldn't complete this request." in it })
            assertFalse("${texts()}", texts().any { "publish_repository" in it })
            assertEquals(1, phone.sent("create_project").size)
        }
    }

    @Test
    fun rp09_withoutASignedInGitHubTheOptionIsNotThere() {
        for (github in listOf(null, github("jun").put("status", "missing"), github(null))) {
            val phone = Phone().apply { this.github = github }
            newProject(phone) {
                settleUntil { phone.sent("forge_providers").isNotEmpty() }
                assertTrue("asked", phone.sent("forge_providers").isNotEmpty())
                assertFalse("${texts()}", has("Publish to GitHub"))
            }
        }
    }

    @Test
    fun rp09_aComputerWithoutGitHubDoesNotMakeAnUnpublishedProject() {
        val phone = Phone().apply { connect(BOX, "Linux box") }
        newProject(phone) {
            settleUntil { has("Publish to GitHub") }
            click("Publish to GitHub")
            type("My App", "Project title")
            click(BOX)
            assertTrue("${texts()}", settleUntil { has("GitHub is not ready on this computer. Sign in there, or turn this off.") })
            assertFalse(isEnabled("Add project"))
            assertFalse("${texts()}", has("Folder path"))
            click("Publish to GitHub")
            assertTrue("${texts()}", settleUntil { has("Folder path") })
        }
        assertEquals(0, phone.sent("create_project").size)
    }

    @Test
    fun rp09_signingInToGitHubOnTheComputerTurnsAddProjectOn() {
        val phone = Phone().apply { connect(BOX, "Linux box") }
        newProject(phone) {
            settleUntil { has("Publish to GitHub") }
            click("Publish to GitHub")
            type("My App", "Project title")
            click(BOX)
            assertTrue("${texts()}", settleUntil { has("GitHub is not ready on this computer. Sign in there, or turn this off.") })
            assertFalse(isEnabled("Add project"))
            phone.gitHubOn = setOf(HUB, BOX)
            assertTrue("${texts()}", settleUntil { isEnabled("Add project") })
        }
    }

    @Test
    fun rp09_anExistingFolderNeedsItsPath() {
        val phone = Phone()
        phone.screen(GoatRoute.AddProjectLocal()) { nav -> nav.topRoute?.let { route -> registryOf(nav).Content(route) } }.use {
            settleUntil { has("/home/jun") }
            type("My App", "Project title")
            type("", "Folder path")
            assertFalse("a new project would be made instead", isEnabled("Add project"))
            type("/home/jun/app", "Folder path")
            assertTrue(isEnabled("Add project"))
        }
    }

    // ---- NQ-05: a pasted photo over 10 MB ----

    private fun largePhoto(): ByteArray {
        val side = 3_000
        val random = Random(7)
        val pixels = IntArray(side * side) { random.nextInt() or (0xFF shl 24) }
        val out = ByteArrayOutputStream()
        Bitmap.createBitmap(pixels, side, side, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.JPEG, 100, out)
        return out.toByteArray().also { assertTrue("${it.size}", it.size > TEN_MB) }
    }

    @Test
    fun nq05_aPastedPhotoOver10MbIsMadeSmaller() {
        val photo = largePhoto()
        val uri = Uri.parse("content://b25.clip/camera.png")
        shadowOf(context.contentResolver).registerInputStreamSupplier(uri) { ByteArrayInputStream(photo) }
        org.robolectric.shadows.ShadowContentResolver.registerProviderInternal("b25.clip", OneFile("camera.png", "image/png", photo))
        val pasted = pastedImageAttachments(context, listOf(uri)).single()
        assertEquals("camera.jpg" to "image/jpeg", pasted.name to pasted.mimeType)
        val file = File(Uri.parse(pasted.uriString).path!!)
        assertTrue(file.length() in 1..TEN_MB)
        assertEquals(file.length(), pasted.sizeBytes)
        assertEquals(2_000, BitmapFactory.decodeFile(file.path).width)
    }

    // ---- N-08, NQ-10: branches ----

    @Test
    fun n08_aRemoteBranchBecomesTheLocalOneTheComputerCheckedOut() = runBlocking<Unit> {
        val phone = Phone()
        phone.open()
        val remote = phone.draft().availableBranches.single { it.isRemote }
        assertNull(phone.controller.selectBranch("r1", phone.project, remote))
        assertEquals("feature", phone.draft().selectedBranch)
        val strategy = phone.send().getJSONObject("workspaceStrategy")
        assertEquals("root" to "feature", strategy.getString("type") to strategy.getString("branch"))
        assertEquals("local_draft", phone.sent("git_checkout_branch").single().getString("cwdOnlyIntent"))
    }

    private fun branches(phone: Phone, verify: Beta25TestScreen.() -> Unit) =
        phone.screen(GoatRoute.NewTaskBranch) { NewTaskBranchScreen(phone.live, phone.flow) }.use(verify)

    @Test
    fun nq10_aBranchIsCreatedFromTheSearch() {
        val phone = Phone()
        phone.open()
        branches(phone) {
            settleUntil { has("main") }
            assertFalse("nothing to name yet", has("Create branch"))
            type("main")
            settleUntil { !has("origin/feature") }
            assertFalse("main exists", has("Create branch"))
            type("my idea")
            assertTrue("${texts()}", settleUntil { has("Create branch") })
            assertTrue("${texts()}", has("my-idea"))
            click("Create branch")
            assertTrue(settleUntil { phone.draft().selectedBranch == "my-idea" && navigator.topRoute is GoatRoute.Thread })
        }
        val sent = phone.sent("git_create_branch").single()
        assertEquals("/work/goat" to "my-idea", sent.getString("cwd") to sent.getString("branch"))
        assertEquals(true to "local_draft", sent.getBoolean("checkout") to sent.getString("cwdOnlyIntent"))
        assertEquals("my-idea", runBlocking { phone.send() }.getJSONObject("workspaceStrategy").getString("branch"))
    }

    @Test
    fun nq10_aRefusedBranchKeepsThePickerOpen() {
        val phone = Phone()
        phone.open()
        branches(phone) {
            type("later")
            settleUntil { has("Create branch") }
            phone.refs += ref("later")
            click("Create branch")
            assertTrue("${texts()}", settleUntil { has("Could not create branch") })
            assertTrue(navigator.topRoute is GoatRoute.NewTaskBranch)
            assertNull(phone.draft().selectedBranch)
        }
    }

    @Test
    fun nq10_aNewWorktreeOnlyChoosesItsBase() {
        val phone = Phone()
        phone.open()
        phone.controller.setWorkspaceMode("r1", NewTaskWorkspaceMode.WORKTREE)
        branches(phone) {
            type("my-idea")
            settleUntil { has("No matching branches") }
            assertFalse("${texts()}", has("Create branch"))
        }
    }

    // ---- CT-14, CT-16, CT-28, CT-35: mentions ----

    private fun composer(phone: Phone, text: String, verify: Beta25TestScreen.() -> Unit) {
        phone.open()
        phone.controller.setText("r1", text)
        phone.screen(null) { NewTaskDraftScreen(DRAFT, phone.live, phone.flow) }.use(verify)
    }

    @Test
    fun ct14_aMentionPickedBeforeAWordLeavesTheWordAlone() {
        val phone = Phone()
        composer(phone, "@bug please") {
            moveCaret(1)
            typeAtCaret("b")
            assertEquals("@bbug please", phone.draft().text)
            assertTrue("${texts()}", settleUntil { has("Browser") })
            click("Browser")
        }
        assertEquals("[@Browser](capability:browser) bug please", phone.draft().text)
    }

    @Test
    fun ct14_theMenuFollowsTheCaret() {
        val phone = Phone()
        composer(phone, "@bro then @pho") {
            settleUntil { has("Phone") }
            moveCaret(4)
            assertTrue("${texts()}", settleUntil { has("Browser") && !has("Phone") })
            click("Browser")
        }
        assertEquals("[@Browser](capability:browser) then @pho", phone.draft().text)
    }

    @Test
    fun ct28_anAppIsMentionedAsOnePiece() {
        val phone = Phone()
        composer(phone, "@app:no") {
            assertTrue("${texts()}", settleUntil { has("Notes [beta]") })
            click("Notes [beta]")
            assertEquals("[@Notes &#91;beta&#93;](app:com.apple.Notes) ", phone.draft().text)
        }
        val sent = runBlocking { phone.controller.start("r1", phone.project); phone.sent("start_thread").single() }
        val record = sent.getJSONArray("contextRecords").getJSONObject(0)
        assertEquals("app" to "com.apple.Notes", record.getString("kind") to record.getString("appBundleId"))
        assertEquals(1, sent.getJSONArray("contextRecords").length())
    }

    @Test
    fun ct35_pastedAppAndThreadLinksAreSentAsRecords() = runBlocking<Unit> {
        val phone = Phone()
        phone.open()
        phone.controller.setText("r1", "Read [Thread: Old work](thread:studio:thr_1), [Thread: Here](thread:thr_2) and [@Notes](app:com.apple.Notes), not `[@Mail](app:com.apple.mail)`")
        assertTrue(phone.controller.start("r1", phone.project) is NewTaskStartOutcome.Started)
        val records = phone.sent("start_thread").single().optJSONArray("contextRecords") ?: JSONArray()
        val byTarget = (0 until records.length()).map(records::getJSONObject).associateBy { it.optString("threadId").ifEmpty { it.optString("appBundleId") } }
        assertEquals(setOf("thr_1", "thr_2", "com.apple.Notes"), byTarget.keys)
        assertEquals("studio", byTarget.getValue("thr_1").getJSONObject("machine").getString("nodeId"))
        assertEquals("Old work", byTarget.getValue("thr_1").getString("title"))
        assertFalse(byTarget.getValue("thr_2").has("machine"))
        assertEquals("Notes", byTarget.getValue("com.apple.Notes").getString("name"))
    }

    @Test
    fun ct16_anUnsentDraftIsNamedByLabelsNotLinks() {
        fun title(text: String) = newTaskPendingDraftTitle(NewTaskDraftState("r", text = text))
        assertEquals("@Browser check Old [work] in feed.kt", title("[@Browser](capability:browser)  check [Old &#91;work&#93;](goat-thread://v1/thr_1) in [feed.kt](src/a%20b/feed.kt)"))
        val long = "[Notes](app:com.apple.Notes) " + "x".repeat(80)
        assertEquals("shortened after the links are gone", "Notes " + "x".repeat(63) + "...", title(long))
        assertEquals("![shot](a.png) and `[a](b)`", title("![shot](a.png) and `[a](b)`"))
    }

    private class OneFile(private val name: String, private val type: String, private val bytes: ByteArray) : android.content.ContentProvider() {
        override fun onCreate() = true
        override fun getType(uri: Uri) = type
        override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?) =
            android.database.MatrixCursor(arrayOf("_display_name", "_size")).apply { addRow(arrayOf<Any>(name, bytes.size.toLong())) }
        override fun insert(uri: Uri, values: android.content.ContentValues?): Uri? = null
        override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
        override fun update(uri: Uri, values: android.content.ContentValues?, selection: String?, args: Array<out String>?) = 0
    }

    private companion object {
        const val HUB = "env-hub-1"
        const val BOX = "env-box-1"
        const val STUDIO = "studio-node"
        const val TEN_MB = 10L * 1024 * 1024
        val DRAFT = GoatThreadDraft("r1", HUB, "goat")
        val WIRE_KEYS = setOf("type", "reqId", "clientRequestId")

        fun refuse(message: String) = false to JSONObject().put("message", message).toString()

        fun ref(name: String, current: Boolean = false, remote: Boolean = false): JSONObject =
            JSONObject().put("name", name).put("current", current).put("isDefault", name == "main").put("isRemote", remote).put("worktreePath", JSONObject.NULL)

        fun github(account: String?): JSONObject {
            val auth = JSONObject().put("status", if (account == null) "unauthenticated" else "authenticated").put("account", account ?: JSONObject.NULL).put("host", "github.com").put("detail", JSONObject.NULL)
            return JSONObject().put("kind", "github").put("label", "GitHub").put("status", "available").put("auth", auth).put("publishAuth", JSONObject(auth.toString()))
        }

        fun selection(instance: String, model: String, vararg options: Pair<String, Any>): JSONObject = JSONObject().put("instanceId", instance).put("model", model)
            .put("options", JSONArray(options.map { (id, value) -> JSONObject().put("id", id).put("value", value) }))

        fun select(id: String, label: String, vararg values: Pair<String, String>): JSONObject = JSONObject().put("id", id).put("type", "select").put("label", label)
            .put("options", JSONArray(values.map { (value, name) -> JSONObject().put("id", value).put("label", name) }))

        fun toggle(id: String, label: String): JSONObject = JSONObject().put("id", id).put("type", "boolean").put("label", label)

        fun provider(id: String, name: String, model: String, vararg options: JSONObject): JSONObject = JSONObject().put("instanceId", id).put("driver", id).put("displayName", name).put("enabled", true).put(
            "probe",
            JSONObject().put("installed", true).put("auth", JSONObject().put("status", "authenticated")).put(
                "models", JSONArray().put(JSONObject().put("slug", model).put("name", model).put("capabilities", JSONObject().put("optionDescriptors", JSONArray(options.toList())))),
            ),
        )

        fun signedOut(provider: JSONObject) = JSONObject(provider.toString()).apply { getJSONObject("probe").put("auth", JSONObject().put("status", "unauthenticated")) }

        fun notInstalled(provider: JSONObject) = JSONObject(provider.toString()).apply { getJSONObject("probe").put("installed", false) }

        val LEVELS = arrayOf("low" to "Low", "medium" to "Medium", "high" to "High")
        val CLAUDE get() = provider(
            "claude", "Claude", "opus", select("effort", "Reasoning", *LEVELS), toggle("thinking", "Thinking").put("currentValue", true),
            toggle("ultracode", "Ultracode"), toggle("fastMode", "Fast mode"), select("contextWindow", "Context Window", "200k" to "200k", "1m" to "1M"),
        )
        val CODEX get() = provider(
            "codex", "Codex", "gpt-6.3-astra", select("reasoningEffort", "Reasoning", *LEVELS),
            select("serviceTier", "Service Tier", "default" to "Standard", "fast" to "Fast"), toggle("persistenceMode", "Persistence mode"),
        )
        val OPENCODE get() = provider("opencode", "OpenCode", "big-pickle", select("variant", "Variant", *LEVELS))
    }
}
