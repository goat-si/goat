package si.goat.mobile.features.settings.projectoverview.servers

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import java.time.Duration
import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.ffi.DirectProjectServersUniFfi
import si.goat.mobile.designsystem.components.GoatSheetSurface
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.projectoverview.ProjectEditAccess
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/**
 * Local servers in Project overview. The rules are the shared core's: these tests give the page the core's own answers
 * (crates/goat2-client-core/tests/fixtures/project-servers.json), and run the same cases through the library when a build has it.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ProjectServersTest {
    private val fixture: JSONObject = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-core/tests/fixtures/project-servers.json") }.first { it.isFile }.let { JSONObject(it.readText()) }

    private fun cases(key: String): List<JSONObject> = fixture.getJSONArray(key).let { all -> List(all.length(), all::getJSONObject) }

    /** The same JSON, whatever the order of its keys. */
    private fun plain(value: Any?): Any? = when (value) {
        is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
        is JSONArray -> List(value.length()) { plain(value.get(it)) }
        is Number -> value.toLong()
        JSONObject.NULL -> null
        else -> value
    }

    private fun envelope(case: JSONObject?): String {
        val expect = case?.getJSONObject("expect")
        return if (expect?.has("data") == true) JSONObject().put("ok", true).put("data", expect.get("data")).toString() else """{"ok":false}"""
    }

    /** Answers with the shared cases, and with nothing for an input that is not one of them. */
    private val golden = ProjectServersRules(
        isAvailable = { status -> cases("available").first { plain(it.get("status")) == plain(JSONObject(status)) }.getBoolean("expect") },
        request = { step -> envelope(cases("requests").firstOrNull { plain(it.get("step")) == plain(JSONObject(step)) }) },
        project = { reply, canOperate, canWrite ->
            val access = mapOf("canOperate" to canOperate, "canWriteSettings" to canWrite)
            envelope(cases("projections").firstOrNull { plain(it.get("reply")) == plain(JSONObject(reply)) && plain(it.get("access")) == access })
        },
        logs = { reply -> envelope(cases("logs").firstOrNull { plain(it.get("reply")) == plain(JSONObject(reply)) }) },
        failure = { code -> cases("failures").first { plain(it.get("code")) == code }.getString("expect") },
    )

    private fun reply(key: String, name: String): CoreValueResult<String> {
        val reply = cases(key).first { it.getString("name") == name }.getJSONObject("reply")
        return CoreValueResult.Success(JSONObject().put("projectServers", reply).toString())
    }

    /** Answers a list with [list], logs with [logs], and any other step with [step]. */
    private inner class Computer {
        var list = reply("projections", "every status")
        var logs = reply("logs", "plain")
        var step: CoreValueResult<String> = CoreValueResult.Success("""{"projectServers":{"servers":[]}}""")
        val sent = mutableListOf<Pair<String, JSONObject>>()
        val ids = mutableListOf<String>()
        /** When set, an answer waits for it. */
        var gate: CompletableDeferred<Unit>? = null
        val send: ProjectServersSend = { method, params, id ->
            sent += method to params
            ids += id
            val answer = when (method) {
                "project_server_list" -> list
                "project_server_logs" -> logs
                else -> step
            }
            gate?.await()
            answer
        }
        val steps get() = sent.map { it.first.removePrefix("project_server_") }
    }

    private val full = ProjectEditAccess(canOperate = true, canWriteSettings = true)

    private fun loaded(computer: Computer, access: ProjectEditAccess = full) =
        ProjectServersViewModel("prj_1", computer.send, golden, CoroutineScope(Dispatchers.Unconfined)).also { it.load(access) }

    private val ProjectServersViewModel.state get() = uiState.value
    private fun ProjectServersViewModel.server(id: String = "srv_web") = state.page!!.servers.first { it.id == id }
    private fun ProjectServersViewModel.choose(name: String) = server().let { choose(it.action(name)!!, it) }

    @Before
    fun reset() = ThreadHostAccessStore.clearForTesting()

    @Test
    fun thePageShowsEveryServerAsTheCoreSays() {
        val computer = Computer()
        val page = loaded(computer).state.page!!
        val expect = cases("projections")[0].getJSONObject("expect").getJSONObject("data")
        assertEquals(expect.getInt("active"), page.active)
        assertTrue(page.canStopAll)
        assertEquals(listOf("running", "starting", "running", "crashed", "stopped", "stopped"), page.servers.map { it.status })
        assertEquals(listOf(null, null, null, 3, null, null), page.servers.map { it.exitCode })
        assertEquals(listOf("srv_kept"), page.servers.filter { it.keepRunning }.map { it.id })
        assertEquals("prj_1", computer.sent.single().second.getString("projectId"))
    }

    /** A code of the core without words would show nothing, or a wrong state. */
    @Test
    fun everyCodeOfTheCoreHasItsOwnWords() {
        val reasons = listOf(
            "exited", "idle_timeout", "loopback_unverified", "loopback_violation", "memory_limit_exceeded", "signaled", "start_failed", "terminal_lost",
        )
        for (strings in listOf(ProjectServersStrings(Locale.US), ProjectServersStrings(Locale.KOREA))) {
            val states = listOf("starting", "running", "stopped", "crashed", "unknown").map(strings::status)
            assertEquals(states.size, states.toSet().size)
            val words = (reasons + "other").map { strings.reason(it, null) }
            assertEquals(words.size, words.filterNotNull().toSet().size)
            assertTrue(strings.reason("exited", 3)!!.contains("3"))
            assertNull(strings.reason(null, null))
        }
    }

    @Test
    fun aStepIsSentAndTheListIsReadAgain() {
        val computer = Computer()
        val model = loaded(computer)
        model.open("srv_web")
        assertEquals("ready\nGET /", model.state.output?.text)
        computer.sent.clear()
        model.choose("stop")
        assertEquals(listOf("action", "list", "logs"), computer.steps)
        assertEquals("stop", computer.sent.first().second.getString("action"))
        assertFalse(model.state.isBusy)
        assertEquals(computer.ids.size, computer.ids.toSet().size)
    }

    @Test
    fun aStepThatIsNotAvailableIsNotSent() {
        val computer = Computer()
        val model = loaded(computer)
        val kept = model.server("srv_kept")
        model.choose(kept.action("open")!!, kept)
        val crashed = model.server("srv_crash")
        model.choose(crashed.action("stop")!!, crashed)
        assertEquals(listOf("list"), computer.steps)
    }

    @Test
    fun removingAsksFirstAndClosesTheServer() {
        val computer = Computer()
        val model = loaded(computer)
        model.open("srv_web")
        computer.sent.clear()
        model.choose("remove")
        assertEquals("stops_and_removes", (model.state.prompt as ProjectServerPrompt.Remove).confirm)
        model.dismissPrompt()
        model.agree()
        assertTrue(computer.sent.isEmpty())
        model.choose("remove")
        computer.list = reply("projections", "no servers")
        model.agree()
        assertEquals(listOf("action", "list"), computer.steps)
        assertEquals("remove", computer.sent.first().second.getString("action"))
        assertNull(model.state.openId)
        assertTrue(model.state.page!!.servers.isEmpty())
    }

    @Test
    fun keepingAServerOnAsksFirstAndLettingItGoDoesNot() {
        val computer = Computer()
        val model = loaded(computer)
        computer.sent.clear()
        model.setKeepRunning(model.server(), true)
        assertTrue(computer.sent.isEmpty())
        assertTrue(model.state.prompt is ProjectServerPrompt.Keep)
        model.agree()
        assertEquals(listOf("set_keep_running", "list"), computer.steps)
        assertTrue(computer.sent.first().second.getBoolean("keepRunning"))
        computer.sent.clear()
        // The golden request is for srv_web.
        model.setKeepRunning(model.server("srv_kept").copy(id = "srv_web"), false)
        assertNull(model.state.prompt)
        assertFalse(computer.sent.first().second.getBoolean("keepRunning"))
    }

    @Test
    fun aPhoneThatMayOnlyReadSendsNoStep() {
        val computer = Computer()
        computer.list = reply("projections", "a phone that may only read")
        val model = loaded(computer, ProjectEditAccess(canOperate = false, canWriteSettings = true))
        assertTrue(model.state.page!!.readOnly)
        listOf("open", "restart", "stop", "remove").forEach { model.choose(it) }
        model.setKeepRunning(model.server(), true)
        model.stopAll()
        assertNull(model.state.prompt)
        assertEquals(listOf("list"), computer.steps)
        model.open("srv_web")
        assertEquals("ready\nGET /", model.state.output?.text)
    }

    @Test
    fun stoppingAllAsksFirstAndNamesTheProject() {
        val computer = Computer()
        val model = loaded(computer)
        model.stopAll()
        assertEquals(ProjectServerPrompt.StopAll, model.state.prompt)
        computer.sent.clear()
        model.agree()
        assertEquals(listOf("stop_all", "list"), computer.steps)
        assertEquals("prj_1", computer.sent.first().second.getString("projectId"))
    }

    /** A restart can stop the server and then fail, so the page shows both what went wrong and where things stand. */
    @Test
    fun aFailedStepKeepsItsMessageAndTheListIsReadAgain() {
        for ((code, problem) in listOf(
            "failed_precondition" to ProjectServersProblem.Refused("No port is free."),
            "permission_denied" to ProjectServersProblem.Refused("No port is free."),
            "outcome_unknown" to ProjectServersProblem.Unsure("No port is free."),
            null to ProjectServersProblem.Unsure("No port is free."),
            "not_found" to ProjectServersProblem.Gone,
        )) {
            val computer = Computer()
            val model = loaded(computer)
            computer.sent.clear()
            computer.step = CoreValueResult.Failure("No port is free.", errorCode = code)
            computer.list = reply("projections", "no servers")
            model.choose("restart")
            assertEquals("$code", problem, model.state.problem)
            assertEquals("$code", listOf("action", "list"), computer.steps)
            assertTrue("$code", model.state.page!!.servers.isEmpty())
            assertFalse("$code", model.state.isHidden)
        }
    }

    @Test
    fun aComputerThatDoesNotLetThisPhoneSeeThemShowsNothing() {
        val computer = Computer()
        val servers = computer.list
        computer.list = CoreValueResult.Failure("Not allowed.", errorCode = "permission_denied")
        val model = loaded(computer)
        assertTrue(model.state.isHidden)
        computer.list = servers
        model.load()
        assertFalse(model.state.isHidden)
        assertNull(model.state.problem)
    }

    @Test
    fun aFailedLoadCanBeRetriedAndKeepsWhatWasShown() {
        val computer = Computer()
        val servers = computer.list
        computer.list = CoreValueResult.Failure("Offline.")
        val model = loaded(computer)
        assertNull(model.state.page)
        assertEquals(ProjectServersProblem.Unsure("Offline."), model.state.problem)
        computer.list = servers
        model.load()
        assertNull(model.state.problem)
        computer.list = CoreValueResult.Success("""{"projectServers":{}}""")
        model.load()
        assertEquals(ProjectServersProblem.Unreadable, model.state.problem)
        assertEquals(6, model.state.page!!.servers.size)
    }

    @Test
    fun anOldAnswerNeverReplacesANewerOne() {
        val computer = Computer()
        val model = loaded(computer)
        val gate = CompletableDeferred<Unit>()
        computer.gate = gate
        model.load()
        computer.gate = null
        computer.list = reply("projections", "no servers")
        model.load()
        gate.complete(Unit)
        assertTrue(model.state.page!!.servers.isEmpty())
        assertFalse(model.state.isLoading)
    }

    /** A changed permission or a reconnect reads the list while a step is under way. */
    @Test
    fun anotherReadingNeitherHidesWhatWentWrongNorEndsTheStepEarly() {
        val computer = Computer()
        val model = loaded(computer)
        computer.step = CoreValueResult.Failure("No port is free.", errorCode = "failed_precondition")
        val step = CompletableDeferred<Unit>()
        computer.gate = step
        model.choose("restart")
        val list = CompletableDeferred<Unit>()
        computer.gate = list
        step.complete(Unit)
        model.load(full)
        list.complete(Unit)
        assertEquals(ProjectServersProblem.Refused("No port is free."), model.state.problem)
        assertFalse(model.state.isBusy)
        assertFalse(model.state.isLoading)

        val last = CompletableDeferred<Unit>()
        computer.gate = last
        model.choose("restart")
        assertTrue(model.state.isBusy)
        model.load(full)
        assertTrue(model.state.isBusy)
        last.complete(Unit)
        assertFalse(model.state.isBusy)
        model.refresh()
        assertNull(model.state.problem)
    }

    @Test
    fun theOutputOfAClosedServerIsNotShown() {
        val computer = Computer()
        val model = loaded(computer)
        val gate = CompletableDeferred<Unit>()
        computer.gate = gate
        model.open("srv_web")
        model.close()
        gate.complete(Unit)
        assertNull(model.state.output)
        assertFalse(model.state.isReadingOutput)
    }

    @Test
    fun startingTheIdleTimeAgainIsConfirmedOnThePage() {
        val computer = Computer()
        val model = loaded(computer)
        model.open("srv_web")
        model.choose("open")
        assertEquals("open", computer.sent.first { it.first == "project_server_action" }.second.getString("action"))
        assertTrue(model.state.isIdleReset)
        computer.step = CoreValueResult.Failure("Offline.")
        model.choose("open")
        assertFalse(model.state.isIdleReset)
    }

    /** With the library the answer is the core's. Without it no machine has servers. */
    @Test
    fun theHostStatusSaysWhetherAMachineHasThem() {
        val hasLibrary = DirectProjectServersUniFfi.isAvailable("""{"projectServers":true}""")
        ThreadHostAccessStore.acceptFrame("studio", JSONObject("""{"type":"host_status","projectServers":true}"""))
        assertEquals(hasLibrary, ThreadHostAccessStore.snapshot.value.byEnvironment.getValue("studio").runsProjectServers)
        ThreadHostAccessStore.acceptFrame("studio", JSONObject("""{"type":"host_status"}"""))
        assertFalse(ThreadHostAccessStore.snapshot.value.byEnvironment.getValue("studio").runsProjectServers)
    }

    @Test
    fun theLibraryAnswersTheSharedCases() {
        assumeTrue("this build has no Rust library", DirectProjectServersUniFfi.isAvailable("""{"projectServers":true}"""))
        fun check(answer: String, case: JSONObject) {
            val root = JSONObject(answer)
            val expect = case.getJSONObject("expect")
            assertEquals("$case", plain(expect.opt("data")), plain(root.opt("data")))
            assertEquals("$case", expect.opt("error"), root.optJSONObject("error")?.getString("code"))
        }
        for (case in cases("requests")) check(DirectProjectServersUniFfi.request(case.getJSONObject("step").toString()), case)
        for (case in cases("projections")) {
            val access = case.getJSONObject("access")
            val shown = DirectProjectServersUniFfi.project(
                case.getJSONObject("reply").toString(), access.getBoolean("canOperate"), access.getBoolean("canWriteSettings"),
            )
            check(shown, case)
        }
        for (case in cases("logs")) check(DirectProjectServersUniFfi.logs(case.getJSONObject("reply").toString()), case)
        for (case in cases("available")) assertEquals(case.getBoolean("expect"), DirectProjectServersUniFfi.isAvailable(case.get("status").toString()))
        for (case in cases("failures")) assertEquals(case.getString("expect"), DirectProjectServersUniFfi.failure(plain(case.get("code")) as String?))
    }

    /** Opt-in evidence for a pull request: the section and one server in Light and Dark. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "w402dp-h1100dp-xhdpi")
    fun writesHeadlessRenders() {
        val directory = System.getenv("PROJECT_SERVERS_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        assumeTrue("set PROJECT_SERVERS_RENDER_DIR to write headless renders", directory != null)
        directory!!.mkdirs()
        Dispatchers.resetMain()
        for ((name, id) in listOf("section" to null, "server" to "srv_web", "crashed" to "srv_crash")) {
            for ((isDark, suffix) in listOf(false to "light", true to "dark")) {
                val model = loaded(Computer())
                val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
                val activity = controller.get()
                activity.setContent {
                    GoatNativeTheme(darkTheme = isDark) {
                        Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                            if (id == null) {
                                Column(Modifier.padding(16.dp)) { ProjectServersSection(model, computer = "Mac Studio", place = "Mac Studio", namesPlace = true) }
                            } else {
                                // The modal sheet has a window of its own, which this picture would not show.
                                model.open(id)
                                GoatSheetSurface(title = model.server(id).name, onClose = {}) {
                                    ProjectServerDetails(model.server(id), model.state, rememberProjectServersStrings(), "Mac Studio", model)
                                }
                            }
                        }
                    }
                }
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
                save(activity.window.decorView, File(directory, "android-project-servers-$name-$suffix.png"))
                controller.pause().stop().destroy()
            }
        }
    }

    private fun save(view: View, file: File) {
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(bitmap))
        file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }
}
