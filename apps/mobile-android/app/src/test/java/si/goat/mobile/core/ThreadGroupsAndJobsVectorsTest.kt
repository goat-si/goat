package si.goat.mobile.core

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustGroupFilter
import si.goat.mobile.core.ffi.RustGroupPageFilter
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.core.ffi.RustSheetThread
import si.goat.mobile.core.ffi.RustSheetThreadKey

/**
 * Replays crates/goat2-client-ffi/tests/fixtures/thread-groups-and-jobs.json, as tests/thread_groups_and_jobs.rs does. With the Rust
 * library in the build this checks the bindings. Without it, it holds the stand-in to the same answers.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadGroupsAndJobsVectorsTest {
    private val rust = DirectThreadGroupsUniFfi
    private val vectors: JSONObject = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-ffi/tests/fixtures/thread-groups-and-jobs.json") }.first { it.isFile }.let { JSONObject(it.readText()) }

    private fun JSONArray.objects() = List(length(), ::getJSONObject)
    private fun JSONArray.strings() = List(length(), ::getString)
    private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)
    private fun cases(name: String) = vectors.getJSONArray(name).objects().also { assertTrue("$name has cases", it.isNotEmpty()) }

    /** JSON without the order of its keys, and with every whole number as a Long. */
    private fun plain(value: Any?): Any? = when (value) {
        null, JSONObject.NULL -> null
        is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
        is JSONArray -> List(value.length()) { plain(value.get(it)) }
        is Int -> value.toLong()
        else -> value
    }

    private fun assertJson(at: String, expected: JSONObject?, actual: String?) = assertEquals(at, plain(expected), plain(actual?.let(::JSONObject)))

    @Test
    fun theLineOfAGroupNamesOnlyCountsAboveZero() = cases("summaries").forEach { case ->
        val counts = case.getJSONObject("counts")
        val parts = rust.groupSummary(
            case.getBoolean("isJob"),
            RustGroupCounts(counts.getLong("total"), counts.getLong("running"), counts.getLong("needsYou"), counts.getLong("unread")),
        ).map {
            when (it) {
                is RustGroupSummaryPart.Threads -> "threads ${it.count}"
                is RustGroupSummaryPart.NeedsYou -> "needsYou ${it.count}"
                is RustGroupSummaryPart.Running -> "running ${it.count}"
                is RustGroupSummaryPart.Unread -> "unread ${it.count}"
                RustGroupSummaryPart.Job -> "job"
            }
        }
        assertEquals(case.getJSONArray("parts").strings(), parts)
    }

    @Test
    fun theFirstRequestAsksOnlyForWhatTheHostAnnounced() = cases("initialPages").forEach {
        assertJson("$it", it.getJSONObject("page"), rust.initialCardsPageJson(it.getJSONArray("capabilities").strings()))
    }

    @Test
    fun aPageOfAGroupAsksFor25Threads() = cases("groupPages").forEach {
        val filter = RustGroupPageFilter.valueOf(it.getString("filter").uppercase())
        assertJson("$it", it.getJSONObject("page"), rust.groupPageJson(it.getString("groupKey"), it.text("nodeId"), filter, it.text("before")))
    }

    @Test
    fun theCountsOfGroupsFollowTheHost() {
        val held = rust.threadGroups()
        for (step in vectors.getJSONObject("groups").getJSONArray("steps").objects()) {
            val frame = step.optJSONObject("apply")
            if (frame != null) {
                assertEquals("$step", step.getBoolean("taken"), held.applyFrameJson(frame.toString()))
            } else {
                val read = step.getJSONObject("markRead")
                assertJson("$step", step.optJSONObject("params"), held.threadGroups(null).firstOrNull { it.groupKey == read.getString("groupKey") }?.let { rust.markGroupReadParamsJson(it, read.text("machineName")) })
            }
            step.optJSONObject("totals")?.let { totals ->
                assertEquals("$step", plain(totals), held.threadGroups(null).associate { it.groupKey to it.counts.total })
            }
        }
    }

    private fun threads(array: JSONArray) = array.objects().map {
        RustSheetThread(
            it.getString("machineId"), it.getString("threadId"), it.getBoolean("running"), it.getBoolean("needsYou"),
            it.getBoolean("unread"), it.getBoolean("archived"), it.getLong("updatedAtMs"), it.getLong("cardSeq"),
        )
    }

    @Test
    fun aThreadSheetOrdersFiltersAndPages() = cases("groupSheets").forEach { case ->
        val sheet = rust.groupSheet()
        var token = 0L
        for (step in case.getJSONArray("steps").objects()) {
            val at = "${case.getString("name")} $step"
            when {
                step.has("upsert") -> sheet.upsert(threads(step.getJSONArray("upsert")))
                step.has("remove") -> sheet.remove(RustSheetThreadKey("m", step.getString("remove")))
                step.has("begin") -> {
                    val load = sheet.beginLoad()
                    assertEquals(at, step.getBoolean("begin"), load != null)
                    if (load != null) {
                        assertEquals(at, step.text("cursor"), load.cursor)
                        token = load.token
                    }
                }
                step.has("finish") -> assertEquals(
                    at, step.getBoolean("taken"),
                    sheet.finishLoad(token, threads(step.getJSONArray("finish")), step.text("nextCursor"), step.getInt("remaining")),
                )
                step.has("fail") -> assertTrue(at, sheet.failLoad(token))
                step.has("close") -> sheet.close()
                else -> {
                    val view = sheet.view(RustGroupFilter.valueOf(step.getString("view").uppercase()))
                    assertEquals(at, step.getJSONArray("threads").strings(), view.threads.map { it.threadId })
                    if (step.has("hasMore")) {
                        assertEquals(at, step.getBoolean("hasMore") to step.getBoolean("loadFailed"), view.hasMore to view.loadFailed)
                    }
                }
            }
        }
    }

    /** "NEEDS_YOU" as the vectors write it. */
    private fun Enum<*>.camel() = name.lowercase().split('_').let { words -> words.first() + words.drop(1).joinToString("") { it.replaceFirstChar(Char::uppercase) } }

    @Test
    fun jobsThatNeedThePersonComeFirstAndOnlyFromAHostThatHasJobs() = cases("jobs").forEach { case ->
        val held = rust.externalJobs()
        held.setSupported(case.getBoolean("supported"))
        assertEquals(case.optJSONArray("changed")?.strings(), held.applyFrameJson(case.getJSONObject("frame").toString()))
        assertEquals(case.getJSONArray("active").strings(), held.active().map { it.jobId })
        case.optJSONArray("statuses")?.let { assertEquals(it.strings(), held.active().map { job -> job.status.camel() }) }
        for (ask in case.getJSONArray("places").objects()) {
            assertEquals("$ask", ask.getString("place"), held.place(ask.text("jobId"), ask.getBoolean("quiet"), ask.getBoolean("pinned")).camel())
        }
    }

    /** The shared vectors have no list of ended jobs yet. */
    @Test
    fun endedJobsAreCountedAndListed() {
        val case = cases("jobs").first { it.getBoolean("supported") }
        val held = rust.externalJobs()
        held.setSupported(true)
        held.applyFrameJson(case.getJSONObject("frame").toString())
        assertEquals(case.getJSONObject("frame").getLong("pastTotal"), held.pastTotal())
        held.disconnected()
        assertEquals("The last count stays", case.getJSONObject("frame").getLong("pastTotal"), held.pastTotal())
        held.setSupported(false)
        assertEquals(0L, held.pastTotal())
        assertJson("first", JSONObject("""{"state":"past","limit":25}"""), rust.pastJobsParamsJson(null))
        assertJson("next", JSONObject("""{"state":"past","limit":25,"cursor":"c"}"""), rust.pastJobsParamsJson("c"))
        val jobs = case.getJSONObject("frame").getJSONArray("active")
        val page = checkNotNull(rust.parseJobListJson(JSONObject().put("jobs", jobs).put("total", 40).put("nextCursor", "c").toString()))
        assertEquals(jobs.objects().map { it.getString("title") }, page.jobs.map { it.title })
        assertEquals(40L to "c", page.total to page.nextCursor)
        assertEquals(null, rust.parseJobListJson("""{"jobs":[],"total":0}""")?.nextCursor)
        for (unreadable in listOf("{}", "no", """{"jobs":[{}],"total":1}""")) assertEquals(unreadable, null, rust.parseJobListJson(unreadable))
    }

    @Test
    fun aJobSheetKeepsItsLoadedPagesWhenItRefreshes() = cases("jobSheets").forEach { case ->
        val sheet = rust.jobSheet("a")
        var token = 0L
        fun ids(cards: List<String>) = cards.map { JSONObject(it).getString("id") }
        for (step in case.getJSONArray("steps").objects()) {
            val at = "${case.getString("name")} $step"
            when {
                step.has("beginRefresh") || step.has("beginMore") -> {
                    val isMore = step.has("beginMore")
                    val load = if (isMore) sheet.beginMore() else sheet.beginRefresh()
                    assertEquals(at, step.getBoolean(if (isMore) "beginMore" else "beginRefresh"), load != null)
                    if (load != null) {
                        assertEquals(at, step.text("cursor"), load.cursor)
                        token = load.token
                    }
                }
                step.has("finish") -> assertEquals(at, step.getBoolean("taken"), sheet.finishLoadJson(token, step.getJSONObject("finish").toString()))
                step.has("fail") -> assertTrue(at, sheet.failLoad(token))
                else -> {
                    val view = sheet.view()
                    assertEquals(at, step.getJSONArray("needsYou").strings(), ids(view.needsYou))
                    assertEquals(at, step.getJSONArray("running").strings(), ids(view.running))
                    assertEquals(at, step.getJSONArray("completed").strings(), ids(view.completed))
                    assertEquals(at, step.getBoolean("hasMore"), view.hasMore)
                    assertEquals(at, plain(step.getJSONArray("pullRequests")), view.pullRequests.map { it.number.toLong() })
                    assertEquals(at, step.getJSONArray("artifacts").strings(), view.artifacts.map { it.title })
                }
            }
        }
    }

    @Test
    fun anAnswerThatCannotBeReadIsAFailedLoadThatCanBeRetried() {
        val sheet = rust.jobSheet("a")
        val first = checkNotNull(sheet.beginRefresh())
        assertEquals(false, sheet.finishLoadJson(first.token, "{}"))
        assertTrue(sheet.view().loadFailed && !sheet.view().isLoading)
        assertNotNull(sheet.beginRefresh())
    }
}
