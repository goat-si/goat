package si.goat.mobile.features.settings.machines.cloudagents

import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult

/** The shared cases of a start (crates/goat2-client-core/tests/fixtures/cloud-agent-start.json), and rules that answer with them. */
internal object CloudStartGolden {
    val start = read("cloud-agent-start.json")
    val agents = read("cloud-agents.json")

    private fun read(name: String): JSONObject = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-core/tests/fixtures/$name") }.first { it.isFile }.let { JSONObject(it.readText()) }

    fun cases(key: String, from: JSONObject = start): List<JSONObject> = from.getJSONArray(key).let { all -> List(all.length(), all::getJSONObject) }
    fun overview(name: String): JSONObject = start.getJSONObject("overviews").getJSONObject(name)

    /** The same JSON, whatever the order of its keys. */
    fun plain(value: Any?): Any? = when (value) {
        is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
        is JSONArray -> List(value.length()) { plain(value.get(it)) }
        is Number -> value.toLong()
        JSONObject.NULL -> null
        else -> value
    }

    private fun same(left: Any?, right: Any?) = plain(left) == plain(right)

    /** What a case expects, as the envelope of the library. */
    private fun envelope(expect: JSONObject?): String =
        if (expect?.has("data") == true) {
            JSONObject().put("ok", true).put("data", expect.get("data")).toString()
        } else {
            JSONObject().put("ok", false).put("error", JSONObject().put("code", expect?.optString("error") ?: "no case")).toString()
        }

    private fun named(case: JSONObject, overview: String) = same(overview(case.getString("overview")), JSONObject(overview))

    val rules = CloudStartRules(
        form = { overview, text ->
            val input = JSONObject(text)
            val items = cases("forms").filter { named(it, overview) }
            val asked = items.firstOrNull {
                val wanted = it.getJSONObject("input")
                same(wanted.optJSONObject("choice") ?: JSONObject(), input.opt("choice")) && same(wanted.opt("change"), input.opt("change"))
            }
            // The Rust replay holds that a choice alone gives the form it came from.
            val kept = items.firstOrNull { same(it.getJSONObject("expect").getJSONObject("data").get("choice"), input.opt("choice")) }
                .takeIf { !input.has("change") }
            envelope((asked ?: kept)?.getJSONObject("expect"))
        },
        request = { overview, text ->
            // The cases leave out a value that is the default.
            val step = JSONObject(text).apply { listOf("refresh", "isAgreed").forEach { if (opt(it) == false) remove(it) } }
            envelope(cases("starts").firstOrNull { named(it, overview) && same(it.get("step"), step) }?.getJSONObject("expect"))
        },
        check = { answer -> envelope(cases("preflights", agents).firstOrNull { same(it.get("result"), JSONObject(answer)) }?.getJSONObject("expect")) },
        retry = { held, isSame -> cases("retries").first { plain(it.opt("held")) == held && it.getBoolean("isSame") == isSame }.getString("expect") },
    )

    val sessionRules = CloudAgentsRules(
        isAvailable = { true },
        project = { answer, _ ->
            envelope(cases("projections", agents).firstOrNull { same(it.get("result"), JSONObject(answer)) }?.getJSONObject("expect"))
        },
        request = { step -> envelope(cases("requests", agents).firstOrNull { same(it.get("step"), JSONObject(step)) }?.getJSONObject("expect")) },
        stepOutcome = { _, code, held -> cases("outcomes").first { plain(it.opt("code")) == code && plain(it.opt("held")) == held }.getString("expect") },
        refreshSettles = { outcome, waited -> outcome == "refused" || waited >= 45_000 },
        limitCents = { _, _ -> null },
    )
}

/** A computer that answers with the shared cases. */
internal class CloudStartComputer {
    /** The accounts as the computer knows them now. */
    var accounts = "now"
    var accountsFailure: CoreValueResult.Failure? = null
    val checks = ArrayDeque(listOf(READY))

    /** Runs while the computer asks the provider about a repository. */
    var whileChecking: (() -> Unit)? = null

    /** Holds one answer about the accounts back until this returns. */
    var whileReading: (suspend () -> Unit)? = null
    val spawns = ArrayDeque<CoreValueResult<String>>()
    val sent = mutableListOf<Pair<JSONObject, String>>()
    val starts get() = sent.filter { it.first.getString("kind") == "spawn" }

    private fun case(key: String, index: Int) = CloudStartGolden.cases(key, CloudStartGolden.agents)[index].getJSONObject("result")
    private fun done(answer: JSONObject) = CoreValueResult.Success(JSONObject().put("cloudAgent", answer).toString())

    val send: CloudAgentsSend = { _, params, id ->
        val request = params.getJSONObject("request")
        sent += request to id
        when (request.getString("kind")) {
            "overview" -> accountsFailure ?: done(CloudStartGolden.overview(accounts)).also { whileReading.also { whileReading = null }?.invoke() }
            "preflight" -> {
                val index = if (checks.size > 1) checks.removeFirst() else checks.first()
                whileChecking.also { whileChecking = null }?.invoke()
                done(case("preflights", index))
            }
            "spawn" -> spawns.removeFirstOrNull() ?: done(case("projections", 1))
            else -> done(case("projections", 0))
        }
    }

    companion object {
        const val READY = 0
        const val NO_ACCESS = 2
        const val UNVERIFIED = 7
    }
}

/** What the phone keeps while the app is closed. */
internal class CloudStartDisk(override var text: String? = null) : CloudStartMemory

/** One run of the app: its clock and held steps, shared by the pages of one test. */
internal class CloudStartPhone(disk: CloudStartDisk = CloudStartDisk(), private var ids: Int = 0) {
    val held = CloudAgentsHeldSteps(disk)
    var nowMs = 1_000_000L

    fun page(computer: CloudStartComputer) = CloudAgentsViewModel(
        send = computer.send, held = held, rules = CloudStartGolden.sessionRules, nowMs = { nowMs }, scope = CoroutineScope(Dispatchers.Unconfined),
        makeId = { "id-${++ids}" }, startRules = CloudStartGolden.rules,
        projects = { listOf(CloudStartProject("p-1", "App", "github.com/acme/app"), CloudStartProject("p-2", "Website", "github.com/acme/web")) },
    )
}
