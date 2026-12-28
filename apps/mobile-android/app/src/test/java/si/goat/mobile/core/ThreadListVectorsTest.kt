package si.goat.mobile.core

import java.io.File
import java.time.OffsetDateTime
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectThreadListUniFfi
import si.goat.mobile.core.ffi.RustFillGroup
import si.goat.mobile.core.ffi.RustFillGroupId
import si.goat.mobile.core.ffi.RustFillPlanner
import si.goat.mobile.core.ffi.RustFillState
import si.goat.mobile.core.ffi.RustFilledGroup
import si.goat.mobile.core.ffi.RustOrderedThread
import si.goat.mobile.core.ffi.RustThreadOrder

/**
 * The order and the background fill of the main thread list. The order replays crates/goat2-client-core/tests/fixtures/thread-order.json, as the
 * Rust and the web client do. With the Rust library in the build this checks the bindings, and without it the stand-in.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadListVectorsTest {
    private fun JSONArray.strings() = List(length(), ::getString)

    @Test
    fun threadsAreOrderedAsOnDesktop() {
        val file = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
            .map { File(it, "crates/goat2-client-core/tests/fixtures/thread-order.json") }.first { it.isFile }
        val cases = JSONObject(file.readText()).getJSONArray("cases")
        assertTrue(cases.length() > 20)
        for (case in List(cases.length(), cases::getJSONObject)) {
            val threads = case.getJSONArray("threads").let { all -> List(all.length(), all::getJSONObject) }.map { thread ->
                fun ms(key: String) = thread.optString(key).takeIf { !thread.isNull(key) }?.let { runCatching { OffsetDateTime.parse(it).toInstant().toEpochMilli() }.getOrNull() }
                RustOrderedThread(thread.getString("id"), ms("createdAt"), ms("updatedAt"))
            }
            for ((order, key) in listOf(RustThreadOrder.LAST_ACTIVITY to "lastActivity", RustThreadOrder.CREATED to "created")) {
                val placed = DirectThreadListUniFfi.orderThreads(threads, order).map { threads[it].id }
                assertEquals("${case.getString("name")} $key", case.getJSONArray(key).strings(), placed)
            }
        }
    }

    private fun id(key: String, node: String? = null) = RustFillGroupId("host", node, key)
    private fun group(key: String, total: Long, at: Long? = 1L, node: String? = null, machine: String = node ?: "host", isOwnerMissing: Boolean = false, isStale: Boolean = false) =
        RustFillGroup(id(key, node), machine, total, at, isOwnerMissing, isStale)

    private fun planner(vararg groups: RustFillGroup) = DirectThreadListUniFfi.fillPlanner().apply { setGroups(groups.toList(), hasEveryRow = true) }
    private fun RustFillPlanner.keys() = nextReads().map { it.id.groupKey }

    @Test
    fun threeGroupsAreReadAtATimeTheNewestFirstAndOneOfUnknownAgeBeforeIt() {
        val planner = planner(group("old", 1, at = 1), group("new", 1, at = 9), group("unknown", 1, at = null), group("middle", 1, at = 5))
        val first = planner.nextReads()
        assertEquals(listOf("unknown", "new", "middle"), first.map { it.id.groupKey })
        assertEquals(emptyList<Any>(), planner.nextReads())
        val page = JSONObject(first.first().pageJson)
        assertEquals(listOf("group", "unknown", 100, "all"), listOf(page.getString("kind"), page.getString("groupKey"), page.getInt("limit"), page.getString("filter")))
        assertEquals(RustFilledGroup(id("unknown"), listOf("a")), planner.finishRead(first.first().token, listOf("a"), null, 3))
        assertNull("an answer counts once", planner.finishRead(first.first().token, listOf("b"), null, 3))
        assertEquals(listOf("old"), planner.keys())
    }

    @Test
    fun aLongGroupIsReadPageByPageAndAFailureWaitsForRetry() {
        val planner = planner(group("g", 150))
        val first = planner.nextReads().single()
        assertNull(planner.finishRead(first.token, List(100) { "t$it" }, "c1", 50))
        val second = planner.nextReads().single()
        assertEquals("c1", JSONObject(second.pageJson).getString("before"))
        planner.failRead(second.token)
        assertTrue(planner.status().hasFailed)
        assertEquals("nothing goes on by itself", emptyList<Any>(), planner.nextReads())
        planner.retry()
        val again = planner.nextReads().single()
        assertEquals("c1", JSONObject(again.pageJson).getString("before"))
        assertEquals(150, planner.finishRead(again.token, List(50) { "u$it" }, null, 1)!!.threadIds.size)
        assertTrue(planner.status().isComplete)
    }

    @Test
    fun pastTheLimitPagesWaitAndProjectsGoBeforeThreadsWithoutALauncher() {
        val planner = planner(group("p", 450, at = 1), group("thread:gone", 155, at = 9, isOwnerMissing = true))
        var read = 0
        while (true) {
            val next = planner.nextReads()
            if (next.isEmpty()) break
            for (page in next) {
                assertEquals("p", page.id.groupKey)
                val from = read
                read = minOf(450, read + 100)
                planner.finishRead(page.token, (from until read).map { "t$it" }, if (read < 450) "c$read" else null, 1)
            }
        }
        assertEquals(450, read)
        assertTrue(planner.status().run { canLoadMore && !isLoading && !isComplete })
        planner.loadMore(emptyList())
        assertEquals(listOf("thread:gone"), planner.keys())
    }

    @Test
    fun aMachineReportedTwiceIsReadOnceAndOneThatIsAwayNot() {
        val planner = planner(group("p", 1, machine = "m"), group("p", 1, node = "n", machine = "m"), group("q", 1, node = "far", isStale = true))
        assertEquals(listOf(null), planner.nextReads().map { it.id.nodeId })
        assertEquals(setOf(id("p"), id("q", "far")), planner.groupStates().keys)
        assertFalse(planner.status().canLoadMore)
        planner.restartHost("host")
        assertEquals(RustFillState.OPEN, planner.groupStates()[id("p")])
        planner.nextReads()
        planner.restartMachine("host", "far")
        assertEquals("the other machine goes on", RustFillState.READING, planner.groupStates()[id("p")])
    }
}
