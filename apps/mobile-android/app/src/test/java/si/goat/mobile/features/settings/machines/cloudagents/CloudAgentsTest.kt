package si.goat.mobile.features.settings.machines.cloudagents

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import java.time.Duration
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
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
import si.goat.mobile.core.ffi.DirectCloudAgentsUniFfi
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/**
 * The cloud agents page. The rules are the shared core's: these tests give the page the core's own answers
 * (crates/goat2-client-core/tests/fixtures/cloud-agents.json), and run the same cases through the library when a build has it.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CloudAgentsTest {
    private val fixture: JSONObject = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-core/tests/fixtures/cloud-agents.json") }.first { it.isFile }.let { JSONObject(it.readText()) }

    private fun cases(key: String): List<JSONObject> = fixture.getJSONArray(key).let { all -> List(all.length(), all::getJSONObject) }

    /** The same JSON, whatever the order of its keys. */
    private fun plain(value: Any?): Any? = when (value) {
        is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
        is JSONArray -> List(value.length()) { plain(value.get(it)) }
        is Number -> value.toLong()
        JSONObject.NULL -> null
        else -> value
    }

    private fun envelope(expect: JSONObject?): String =
        if (expect?.has("data") == true) JSONObject().put("ok", true).put("data", expect.get("data")).toString() else """{"ok":false}"""

    private fun expected(key: String, input: String, json: JSONObject): JSONObject? =
        cases(key).firstOrNull { plain(it.get(input)) == plain(json) }?.getJSONObject("expect")

    /** Answers with the shared cases, and with nothing for an input that is not one of them. */
    private val golden = CloudAgentsRules(
        isAvailable = { status -> cases("available").first { plain(it.get("status")) == plain(JSONObject(status)) }.getBoolean("expect") },
        project = { answer, _ -> envelope(expected("projections", "result", JSONObject(answer))) },
        request = { step ->
            // The cases leave out a value that is the default.
            val json = JSONObject(step).apply { if (opt("allowWake") == false) remove("allowWake") }
            envelope(expected("requests", "step", json))
        },
        isDefinite = { code -> cases("refusals").firstOrNull { !it.isNull("code") && it.getString("code") == code }?.getBoolean("expect") ?: false },
        limitCents = { typed, current ->
            cases("limits").firstOrNull { it.getString("typed") == typed && plain(it.opt("current")) == current?.toLong() }
                ?.let { if (it.isNull("expect")) null else it.getInt("expect") }
        },
    )

    private fun answer(index: Int): CoreValueResult<String> =
        CoreValueResult.Success(JSONObject().put("cloudAgent", cases("projections")[index].getJSONObject("result")).toString())

    private inner class Computer(vararg answers: CoreValueResult<String>) {
        val sent = mutableListOf<Pair<JSONObject, String>>()
        val answers = ArrayDeque(answers.toList())
        val send: CloudAgentsSend = { method, params, id ->
            assertEquals("cloud_agent", method)
            val request = params.getJSONObject("request")
            sent += request to id
            if (request.getString("kind") == "overview") {
                CoreValueResult.Success(JSONObject().put("cloudAgent", fixture.getJSONObject("overview")).toString())
            } else {
                this.answers.removeFirstOrNull() ?: answer(0)
            }
        }
    }

    private fun loaded(computer: Computer): CloudAgentsViewModel {
        var next = 0
        return CloudAgentsViewModel(computer.send, golden, CoroutineScope(Dispatchers.Unconfined)) { "id-${++next}" }.also { it.load() }
    }

    private fun CloudAgentsViewModel.session(id: String) = uiState.value.sessions.first { it.id == id }

    @Before
    fun reset() = ThreadHostAccessStore.clearForTesting()

    @Test
    fun thePageShowsEverySessionAsTheCoreSays() {
        val state = loaded(Computer()).uiState.value
        val expect = cases("projections")[0].getJSONObject("expect").getJSONObject("data")
        val sessions = expect.getJSONArray("sessions")
        assertTrue(state.isLoaded)
        assertEquals(sessions.length(), state.sessions.size)
        assertEquals(expect.getInt("needsYou") to expect.getInt("working"), state.needsYou to state.working)
        state.sessions.forEachIndexed { index, shown ->
            val wanted = sessions.getJSONObject(index)
            assertEquals(wanted.getJSONObject("badge").getString("key"), shown.badge)
            val actions = wanted.getJSONArray("actions").let { all -> List(all.length(), all::getJSONObject) }
            assertEquals(shown.id, actions.filter { it.getBoolean("available") }.map { it.getString("action") }, shown.offered.map { it.action })
        }
    }

    /** A code of the core without words would show nothing, or a wrong state. */
    @Test
    fun everyCodeOfTheCoreHasWords() {
        val state = loaded(Computer()).uiState.value
        for (strings in listOf(CloudAgentsStrings(Locale.US), CloudAgentsStrings(Locale.KOREA))) {
            val unknown = strings.badge("a code nobody knows")
            for (session in state.sessions) {
                assertEquals(session.badge, session.badge == "unrecognized", strings.badge(session.badge) == unknown)
                session.notice?.let { assertNotNull(it, strings.notice(it)) }
                session.actions.forEach { assertNotNull(it.action, strings.action(it.action)) }
            }
        }
        assertEquals("$1.25 of $5.00", CloudAgentsStrings(Locale.US).cost(125, 500))
    }

    @Test
    fun aStepThatCostsMoneyAsksFirstAndSendsNothingUntilThen() {
        val computer = Computer()
        val model = loaded(computer)
        val before = computer.sent.size
        val session = model.session("sleeping")
        model.choose(session.offered.first { it.action == "wake" }, session)
        assertEquals(before, computer.sent.size)
        assertEquals("wake", model.uiState.value.prompt?.action?.action)
        model.dismissPrompt()
        model.agree()
        assertEquals(before, computer.sent.size)
    }

    @Test
    fun aStepThatIsNotOfferedIsNotSent() {
        val computer = Computer()
        val model = loaded(computer)
        val before = computer.sent.size
        val session = model.session("expired")
        assertTrue(session.actions.isNotEmpty())
        session.actions.forEach { model.choose(it, session) }
        assertEquals(before, computer.sent.size)
        assertNull(model.uiState.value.prompt)
    }

    /** The golden requests are for session s-1, so the steps go to a session with that id. */
    private fun step(action: String, confirm: String?, vararg answers: CoreValueResult<String>): Pair<CloudAgentsViewModel, Computer> {
        val computer = Computer()
        val model = loaded(computer)
        computer.sent.clear()
        computer.answers += answers
        val shown = model.session("sleeping").copy(id = "s-1", maxCostCents = 500)
        repeat(answers.size) {
            model.choose(CloudAgentAction(action, available = true, confirm = confirm), shown)
            if (model.uiState.value.prompt != null) {
                model.typeLimit("9")
                model.agree()
            }
        }
        return model to computer
    }

    @Test
    fun anUnansweredStepIsSentAgainWithTheSameRequestId() {
        for (code in listOf(null, "rpc_outcome_unknown", "unknown_outcome", "internal")) {
            val lost = CoreValueResult.Failure("Connection lost.", errorCode = code)
            val (model, computer) = step("wake", "costs_money", lost, lost)
            assertEquals("$code", 2, computer.sent.size)
            assertEquals("$code", 1, computer.sent.map { it.second }.toSet().size)
            assertEquals(CloudAgentsProblem.Unsure("Connection lost."), model.uiState.value.problem)
        }
    }

    @Test
    fun aRefusedStepGetsANewRequestId() {
        for (code in listOf("unavailable", "failed_precondition")) {
            val refused = CoreValueResult.Failure("The account is paused.", errorCode = code)
            val (model, computer) = step("sleep", null, refused, refused)
            assertEquals(code, 2, computer.sent.map { it.second }.toSet().size)
            assertEquals(CloudAgentsProblem.Refused("The account is paused."), model.uiState.value.problem)
        }
    }

    @Test
    fun raisingTheLimitSendsTheTypedAmount() {
        val (_, computer) = step("raise_budget", "costs_money", answer(0))
        assertEquals(900, computer.sent.single().first.getJSONObject("control").getInt("maxCostCents"))
    }

    @Test
    fun aLimitThatIsNotAboveTheOldOneIsNotSent() {
        val computer = Computer()
        val model = loaded(computer)
        val before = computer.sent.size
        val session = model.session("budget")
        model.choose(session.offered.first { it.action == "raise_budget" }, session)
        model.typeLimit("5")
        model.agree()
        assertEquals(before, computer.sent.size)
        assertEquals(CloudAgentsProblem.LimitTooLow, model.uiState.value.problem)
    }

    @Test
    fun aFailedLoadCanBeRetried() {
        val computer = Computer(CoreValueResult.Failure("Offline."))
        val model = loaded(computer)
        assertFalse(model.uiState.value.isLoaded)
        assertEquals(CloudAgentsProblem.Refused("Offline."), model.uiState.value.problem)
        model.load()
        assertTrue(model.uiState.value.isLoaded)
        assertNull(model.uiState.value.problem)
    }

    /** With the library the answer is the core's. Without it no machine runs cloud agents. */
    @Test
    fun theHostStatusSaysWhetherAMachineRunsCloudAgents() {
        val hasLibrary = DirectCloudAgentsUniFfi.isAvailable("""{"cloudAgents":true}""")
        ThreadHostAccessStore.acceptFrame("studio", JSONObject("""{"type":"host_status","cloudAgents":true}"""))
        assertEquals(hasLibrary, ThreadHostAccessStore.snapshot.value.byEnvironment.getValue("studio").runsCloudAgents)
        ThreadHostAccessStore.acceptFrame("studio", JSONObject("""{"type":"host_status"}"""))
        assertFalse(ThreadHostAccessStore.snapshot.value.byEnvironment.getValue("studio").runsCloudAgents)
    }

    @Test
    fun theLibraryAnswersTheSharedCases() {
        assumeTrue("this build has no Rust library", DirectCloudAgentsUniFfi.isAvailable("""{"cloudAgents":true}"""))
        val overview = fixture.getJSONObject("overview").toString()
        fun check(answer: String, expect: JSONObject) {
            val root = JSONObject(answer)
            assertEquals(plain(expect.opt("data")), plain(root.opt("data")))
            assertEquals(expect.opt("error"), root.optJSONObject("error")?.getString("code"))
        }
        for (case in cases("projections")) {
            val seen = if (case.optBoolean("overview")) overview else ""
            check(DirectCloudAgentsUniFfi.project(case.getJSONObject("result").toString(), seen), case.getJSONObject("expect"))
        }
        for (case in cases("requests")) check(DirectCloudAgentsUniFfi.request(case.getJSONObject("step").toString()), case.getJSONObject("expect"))
        for (case in cases("available")) assertEquals(case.getBoolean("expect"), DirectCloudAgentsUniFfi.isAvailable(case.get("status").toString()))
        for (case in cases("refusals")) {
            val code = if (case.isNull("code")) null else case.getString("code")
            assertEquals("$code", case.getBoolean("expect"), DirectCloudAgentsUniFfi.isDefinite(code))
        }
        for (case in cases("limits")) {
            val current = if (case.isNull("current")) null else case.getInt("current")
            val expect = if (case.isNull("expect")) null else case.getInt("expect")
            assertEquals(case.getString("typed"), expect, DirectCloudAgentsUniFfi.limitCents(case.getString("typed"), current))
        }
    }

    /** Opt-in evidence for a pull request: every page in Light and Dark. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = [34], qualifiers = "w402dp-h874dp-xhdpi")
    fun writesHeadlessRenders() {
        val directory = System.getenv("CLOUD_AGENTS_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        assumeTrue("set CLOUD_AGENTS_RENDER_DIR to write headless renders", directory != null)
        directory!!.mkdirs()
        Dispatchers.resetMain()
        val model = loaded(Computer())
        for ((name, session) in listOf("list" to null, "session" to "running", "limit" to "budget")) {
            for ((isDark, suffix) in listOf(false to "light", true to "dark")) {
                val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
                val activity = controller.get()
                activity.setContent {
                    GoatNativeTheme(darkTheme = isDark) {
                        Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen) {
                            CloudAgentsScreen(model, onNavigateBack = {}, initialSessionId = session)
                        }
                    }
                }
                shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
                val view = activity.window.decorView
                val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
                view.draw(Canvas(bitmap))
                File(directory, "android-cloud-agents-$name-$suffix.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
                controller.pause().stop().destroy()
            }
        }
    }
}

