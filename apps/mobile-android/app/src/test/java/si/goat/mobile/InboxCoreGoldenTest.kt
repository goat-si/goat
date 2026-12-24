package si.goat.mobile

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectInboxUniFfi
import si.goat.mobile.core.ffi.InboxAction
import si.goat.mobile.core.ffi.InboxAnswerFailure
import si.goat.mobile.core.ffi.InboxCommand
import si.goat.mobile.core.ffi.InboxComputer
import si.goat.mobile.core.ffi.InboxCore
import si.goat.mobile.core.ffi.InboxEvent
import si.goat.mobile.core.ffi.InboxFacts
import si.goat.mobile.core.ffi.InboxKind
import si.goat.mobile.core.ffi.InboxMachine
import si.goat.mobile.core.ffi.InboxOpenRequest
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.ffi.InboxReadiness
import si.goat.mobile.core.ffi.InboxRef
import si.goat.mobile.core.ffi.InboxRequestTrack
import si.goat.mobile.core.ffi.InboxRoute

/**
 * The shared Inbox vectors, through the bridge the app uses and through [InboxCoreStandIn]. With stub bindings both are the stand-in. With the real
 * bindings (native/goat-pen-rs/scripts/build-host-test-ffi.sh) the bridge is the Rust library, so the two are held to the same answers.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class InboxCoreGoldenTest {
    private val sections: JSONObject = generateSequence(File("").absoluteFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-core/tests/fixtures/inbox-requests.json") }.first { it.isFile }.readText().let { JSONObject(it).getJSONObject("sections") }
    private val cores: List<InboxCore> = listOf(DirectInboxUniFfi, InboxCoreStandIn())

    private fun replay(section: String, answer: InboxCore.(JSONObject) -> Any?, expected: (JSONObject) -> Any?) {
        val cases = sections.getJSONArray(section).let { all -> (0 until all.length()).map(all::getJSONObject) }
        assertTrue(cases.isNotEmpty())
        for (core in cores) for (case in cases) {
            assertEquals("${core.javaClass.simpleName}: ${case.optString("name")}", expected(case), core.answer(case.getJSONObject("input")))
        }
    }

    @Test
    fun oneListAndWhereAnswersGo() = replay("fleet", { input ->
        val fleet = fleet()
        for (step in input.getJSONArray("steps").objects()) when (step.getString("op")) {
            "computers" -> fleet.setComputers(
                step.getJSONArray("computers").objects().map { InboxComputer(it.getString("environmentId"), it.text("nodeId"), it.text("name"), it.getBoolean("isConnected")) },
            )
            "list" -> assertTrue(fleet.applyList(step.getString("environmentId"), step.getJSONArray("items").toString()))
            else -> fleet.removeComputer(step.getString("environmentId"))
        }
        val rows = fleet.rows().map { listOf(it.key, it.environmentId, it.itemId, it.ownerId, it.threadId, it.requestId, it.readiness, it.revision, it.facts, it.routedToParent, it.routeEnvironmentId, it.routeMachine, it.isConnected) }
        rows to input.getJSONArray("refs").objects().map { asked ->
            val ref = asked.getJSONObject("ref")
            when (val route = fleet.answerTarget(InboxRef(ref.text("environmentId"), ref.text("threadId"), ref.text("itemId"), ref.text("requestId")), asked.text("loaded"))) {
                is InboxRoute.To -> listOf(route.environmentId, route.machine, route.threadId, route.requestId)
                is InboxRoute.Refused -> route.why.name
            }
        }
    }) { case ->
        val expected = case.getJSONObject("expect")
        expected.getJSONArray("rows").objects().map {
            listOf(
                it.getString("key"), it.getString("environmentId"), it.getString("itemId"), it.getString("ownerId"), it.getString("threadId"), it.text("requestId"),
                InboxReadiness.valueOf(upper(it.getString("readiness"))), it.getString("revision"), facts(it.getJSONObject("facts")), it.getBoolean("routedToParent"),
                it.getString("routeEnvironmentId"), machine(it.optJSONObject("routeMachine")), it.getBoolean("isConnected"),
            )
        } to expected.getJSONArray("targets").let { all -> (0 until all.length()).map(all::get) }.map { target ->
            if (target is JSONObject) listOf(target.getString("environmentId"), machine(target.optJSONObject("machine")), target.getString("threadId"), target.getString("requestId")) else upper(target as String)
        }
    }

    @Test
    fun theRequestBehindASummary() = replay("matchRequest", { input ->
        val listed = input.getJSONObject("listed")
        val open = input.getJSONArray("open").objects().map {
            InboxOpenRequest(it.getString("requestId"), InboxFacts(kind(it.getString("kind"))), it.optJSONArray("texts").strings(), InboxReadiness.READY, "{}", null)
        }
        matchRequest(listed.text("requestId"), kind(listed.getString("kind")), listed.optJSONArray("words").strings(), open, input.text("keeping"), input.optJSONArray("answered").strings())
    }) { it.text("expect") }

    @Test
    fun theAnswersARequestTakes() = replay("availableActions", { input ->
        availableActions(facts(input.getJSONObject("facts")), InboxPhase.valueOf(upper(input.getString("phase"))), input.getBoolean("canOperate"))
    }) { case -> case.getJSONArray("expect").strings().map { InboxAction.valueOf(upper(it)) } }

    @Test
    fun howAnAnswerIsSent() = replay("actionCommand", { input ->
        input.getJSONArray("actions").strings().associateWith { command(kind(input.getString("kind")), InboxAction.valueOf(upper(it))) }
    }) { case ->
        val expected = case.getJSONObject("expect")
        expected.keys().asSequence().associateWith { name ->
            expected.optJSONObject(name)?.let { InboxCommand(it.getString("command"), it.text("outcome"), it.text("answerType"), it.getBoolean("keepsOpen")) }
        }
    }

    @Test
    fun whatARefusalMeans() = replay("answerFailure", { answerFailure(it.text("reason")) }) { InboxAnswerFailure.valueOf(upper(it.getString("expect"))) }

    @Test
    fun oneRequestFromItsSummaryToItsAnswer() = replay("transitions", { input ->
        var track: InboxRequestTrack = track()
        input.getJSONArray("events").objects().map { event ->
            val next = track.on(event(event))
            track = next ?: track
            listOf(track.phase, track.requestId, track.isListed, track.answeredRequestIds, track.isUnconfirmed, next != null)
        }
    }) { case ->
        case.getJSONArray("expect").objects().map { step ->
            val state = step.getJSONObject("state")
            listOf(
                InboxPhase.valueOf(upper(state.getString("phase"))), state.text("requestId"), state.getBoolean("isListed"), state.getJSONArray("answeredRequestIds").strings(),
                state.getBoolean("isUnconfirmed"), step.getBoolean("isApplied"),
            )
        }
    }

    /** The shared vectors have none for the log of a thread, so the two are compared with each other. */
    @Test
    fun theOpenRequestsOfALog() {
        fun line(seq: Long, type: String, more: String) = """{"seq":$seq,"type":"$type",$more}"""
        val question = """"questions":[{"id":"q","header":"Region","question":"Which region?","options":[{"label":"EU"}]}]"""
        val logs = mapOf(
            "every kind" to listOf(
                line(1, "request.opened", """"requestId":"a","kind":"approval","runId":"r1","itemId":"i1","summary":"Run a command""""),
                line(2, "item.completed", """"runId":"r0","item":{"id":"i1","type":"approval_request","prompt":"old run"}"""),
                line(3, "request.opened", """"requestId":"q","kind":"question","runId":"r1","itemId":"i2","summary":"Which region?""""),
                line(4, "item.completed", """"runId":"r1","item":{"id":"i2","type":"user_input_request",$question}"""),
                line(5, "request.opened", """"requestId":"d","kind":"decision","summary":"Ship it?","options":[{"id":"y","label":"Yes"}]"""),
                line(6, "request.opened", """"requestId":"s","kind":"secret","runId":"r1","summary":"npm","secret":{"kind":"login","label":"npm token"}"""),
                line(7, "request.opened", """"requestId":"h","kind":"handoff","runId":"r1","summary":"Captcha","handoff":{"title":"Solve it"}"""),
                line(8, "request.opened", """"requestId":"g","kind":"signin","runId":"r1","summary":"Sign in""""),
                line(9, "request.opened", """"requestId":"resend:1","kind":"resend","summary":"Send failed""""),
                line(10, "request.opened", """"requestId":"escalation_1","kind":"approval","summary":"Full access""""),
                line(11, "request.opened", """"requestId":"u","kind":"usage_limit","summary":"Limit""""),
                line(12, "request.opened", """"requestId":"n","kind":"new_kind","summary":"What is this?""""),
            ),
            "an item of the same run, and one call of a script" to listOf(
                line(2, "item.completed", """"runId":"r1","item":{"id":"i1","type":"approval_request","prompt":"ls","options":[{"decision":"accept","label":"Yes"},{"decision":"acceptAlways","label":"Always"}]}"""),
                line(1, "request.opened", """"requestId":"a","kind":"approval","runId":"r1","itemId":"i1","summary":"Run""""),
                line(3, "request.opened", """"requestId":"c","kind":"approval","summary":"One call","codeCellApproval":{}"""),
            ),
            "a checkpoint and what came after it" to listOf(
                line(1, "request.opened", """"requestId":"old","kind":"question","summary":"Old?""""),
                line(5, "checkpoint", """"fold":{"openRequests":[{"requestId":"b","kind":"question","origin":"agent","runId":"r1","summary":"B?"},{"requestId":"a","kind":"resend","summary":"A"}]}"""),
                line(6, "request.resolved", """"requestId":"a""""),
                line(7, "request.opened", """"requestId":"gone","kind":"question","summary":"Gone?","responseCapability":"not_resumable""""),
            ),
        )
        for ((name, lines) in logs) {
            val json = JSONArray(lines.map(::JSONObject)).toString()
            fun InboxCore.read() = openRequests(json).map { listOf(it.requestId, it.facts, it.texts, it.readiness, JSONObject(it.openedJson).text("summary"), it.itemJson?.let(::JSONObject)?.text("id")) }
            val (bridge, standIn) = cores.map { it.read() }
            assertTrue(name, bridge.isNotEmpty())
            assertEquals(name, bridge, standIn)
        }
    }

    @Test
    fun aListThatCannotBeReadChangesNothing() {
        for (core in cores) {
            val fleet = core.fleet()
            assertTrue(fleet.applyList("env", """[{"id":"pending:t:r","kind":"resend","status":"open","dock":{"threadId":"t","requestId":"r"}}]"""))
            assertEquals(false, fleet.applyList("env", "{"))
            assertEquals(listOf("r"), fleet.rows().map { it.requestId })
            assertNull(fleet.find(InboxRef(itemId = "other")))
        }
    }

    private fun event(json: JSONObject): InboxEvent = when (val type = json.getString("type")) {
        "listed" -> InboxEvent.Listed(json.text("requestId"), InboxReadiness.valueOf(upper(json.getString("readiness"))), json.getString("revision"))
        "unlisted" -> InboxEvent.Unlisted
        "load" -> InboxEvent.Load
        "loaded" -> InboxEvent.Loaded(json.getString("requestId"), InboxReadiness.valueOf(upper(json.getString("readiness"))))
        "loadedNothing" -> InboxEvent.LoadedNothing
        "loadFailed" -> InboxEvent.LoadFailed
        "submit" -> InboxEvent.Submit(json.getString("requestId"))
        "accepted" -> InboxEvent.Accepted(json.getBoolean("keepsOpen"))
        "reopened" -> InboxEvent.Reopened(json.getString("requestId"))
        "failed" -> InboxEvent.Failed(InboxAnswerFailure.valueOf(upper(json.getString("failure"))))
        else -> error("unknown event $type")
    }

    private fun facts(json: JSONObject) = InboxFacts(kind(json.getString("kind")), json.optJSONArray("approvalDecisions").strings(), json.optBoolean("hasOptions"), json.text("secretKind"))
    private fun machine(json: JSONObject?) = json?.let { InboxMachine(it.getString("nodeId"), it.getString("name")) }
    private fun kind(wire: String) = InboxKind.valueOf(upper(wire))
    private fun upper(camel: String) = camel.replace(Regex("([A-Z])"), "_$1").uppercase()
    private fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)
    private fun JSONArray.objects(): List<JSONObject> = (0 until length()).map(::getJSONObject)
    private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else (0 until length()).map(::getString)
}
