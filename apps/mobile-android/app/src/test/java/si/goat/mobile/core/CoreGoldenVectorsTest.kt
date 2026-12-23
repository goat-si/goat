package si.goat.mobile.core

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectConnectAppsUniFfi
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.BotFaceContractBridge
import si.goat.mobile.features.bots.BotRosterCore
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.LiveBotChatTabRecord
import si.goat.mobile.features.bots.LiveBotProfile
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.bots.chat.GoatBotOnScreenRoute
import si.goat.mobile.features.bots.face.ThreadFaceFacts

/**
 * The golden vectors of goat2-client-core, asked through the calls the app makes. With the Rust library in the build they check the bindings.
 * Without it they hold the stand-ins of src/uniffiStub to the same answers.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CoreGoldenVectorsTest {
    private fun fixture(name: String): JSONObject = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-core/tests/fixtures/$name") }.first { it.isFile }.let { JSONObject(it.readText()) }

    private fun JSONArray.objects() = List(length(), ::getJSONObject)
    private fun JSONObject.strings(key: String) = getJSONArray(key).let { all -> List(all.length(), all::getString) }

    @Test
    fun colorsAndFaces() {
        val sections = fixture("bot-colors.json").getJSONObject("sections")
        val palette = sections.getJSONArray("palette").getJSONObject(0).getJSONArray("expect").objects()
        assertEquals(palette.map { listOf(it.getString("id"), it.getString("label"), it.getString("hex")) }, BotFaceContractBridge.palette.map { listOf(it.id, it.label, it.hex) })
        for (case in sections.getJSONArray("resolve").objects()) {
            val expect = case.getJSONObject("expect")
            val hex = expect.getString("hex").takeIf { expect.getString("source") != "fallback" }
            assertEquals(case.getString("name"), hex, BotFaceContractBridge.isExplicitHexColor(case.getJSONObject("input").getString("color")))
        }
        assertNull(BotFaceContractBridge.isExplicitHexColor(null))
        for (case in sections.getJSONArray("derivedFace").objects()) {
            val face = BotFaceContractBridge.deriveBotFace(case.getJSONObject("input").getString("botId"))
            assertEquals(case.getString("name"), case.getJSONObject("expect").let { it.getString("shape") to it.getString("color") }, face.shape to face.paletteId)
        }
    }

    @Test
    fun phoneSections() {
        var asked = 0
        for (case in fixture("bot-roster-native.json").getJSONObject("sections").getJSONArray("phone").objects()) {
            val input = case.getJSONObject("input")
            val rows = input.getJSONArray("rows").objects()
            // The store sorts by name and holds each bot of one computer once, so rows in another order cannot reach the layout here.
            val inOrder = rows.sortedByDescending { it.optBoolean("isMain") } == rows && rows.map { it.getString("key") }.let { it.distinct() == it && "" !in it }
            if (!inOrder) continue
            asked++
            val hidden = if (input.has("hiddenKeys")) input.strings("hiddenKeys") else emptyList()
            val bots = rows.mapIndexed { index, row ->
                val key = row.getString("key")
                BotRosterEntry(key, "Bot %02d".format(index), isMain = row.optBoolean("isMain"), hidden = key in hidden)
            }
            val sections = BotRosterCore.sections(bots, if (input.isNull("pinnedKeys")) null else input.strings("pinnedKeys"), input.optBoolean("showAll"))
            val expect = case.getJSONObject("expect")
            val answer = listOf(sections.defaultPinnedIds, sections.pinned.map { it.id }, sections.unpinned.map { it.id }, sections.visibleUnpinned.map { it.id }, sections.hidden.map { it.id })
            assertEquals(case.getString("name"), listOf("defaultPinnedKeys", "pinnedKeys", "unpinnedKeys", "visibleUnpinnedKeys", "hiddenKeys").map { expect.strings(it) }, answer)
            assertEquals(
                case.getString("name"), Triple(expect.getInt("foldedUnpinnedCount"), expect.getBoolean("canPinMore"), expect.getBoolean("collapsible")),
                Triple(sections.hiddenCount, sections.canPinMore, sections.collapsible),
            )
        }
        assertTrue("$asked cases", asked >= 7)
    }

    @Test
    fun pins() {
        val bots = ('a'..'h').map { BotRosterEntry("$it", "$it", isMain = it == 'a') }
        assertEquals("The first change starts from the default pins", listOf("a", "b", "c", "d"), BotRosterCore.changePin(bots, null, "d", true))
        assertEquals("Bots that left are dropped", listOf("b", "d"), BotRosterCore.changePin(bots, listOf("gone", "b"), "d", true))
        assertEquals(emptyList<String>(), BotRosterCore.changePin(bots, listOf("b"), "b", false))
        assertNull("Already there", BotRosterCore.changePin(bots, listOf("b"), "b", true))
        assertNull("The main bot is always pinned", BotRosterCore.changePin(bots, listOf("b"), "a", false))
        assertNull("The row is full", BotRosterCore.changePin(bots, listOf("b", "c", "d", "e", "f"), "g", true))
        val oneHidden = bots.map { it.copy(hidden = it.id == "c") }
        assertEquals("A new pin takes the place of a hidden bot", listOf("a", "b", "d", "e", "f", "g"), BotRosterCore.changePin(oneHidden, listOf("a", "b", "c", "d", "e", "f"), "g", true))
    }

    private fun profile(id: String, main: Boolean = false, vararg chats: String) = LiveBotProfile(
        BotRosterEntry(id, id.replaceFirstChar(Char::uppercase), isMain = main), "s-$id", null, chats.map { LiveBotChatTabRecord(it, it, it, closedAt = "2026-01-01".takeIf { _ -> it.startsWith("closed") }) },
    )

    private fun card(thread: String, bot: String? = null, change: ThreadSummary.() -> ThreadSummary = { this }) =
        ThreadSummary("mac::$thread", thread, "", "Mac", "", environmentId = "mac", botId = bot).change()

    private fun rows(vararg cards: ThreadSummary, onScreen: String? = null) = BotRosterCore.rows(
        "mac", listOf(profile("zoe"), profile("ada", chats = arrayOf("chat", "closed")), profile("goat", main = true)), cards.toList(), onScreen?.let { GoatBotOnScreenRoute("mac", it) },
    )

    @Test
    fun rowsAreSortedByNameBehindTheMainBot() = assertEquals(listOf("goat", "ada", "zoe"), rows().map { it.botId })

    @Test
    fun anOpenChatCountsForItsBotAndAClosedOneDoesNot() {
        fun ada(vararg cards: ThreadSummary) = rows(*cards).single { it.botId == "ada" }
        assertTrue(ada(card("chat") { copy(isRunning = true, activeRunStartedAtMs = 5L) }).let { it.working && it.startedAtMs == 5L })
        assertTrue(ada(card("chat") { copy(needsAttention = true) }).waiting)
        assertEquals(false, ada(card("closed") { copy(isRunning = true) }).working)
        assertEquals("A request goes before a run", true to false, ada(card("s-ada") { copy(isRunning = true, needsAttention = true) }).let { it.waiting to it.working })
        assertEquals(3, ada(card("s-ada") { copy(unreadCount = 1) }, card("chat") { copy(unreadCount = 2) }, card("closed") { copy(unreadCount = 4) }).unreadCount)
    }

    @Test
    fun aFailedChatAsksForNothingAndAChatWithoutAWorkspaceDoesNoWork() {
        val failed = card("s-ada") { copy(isRunning = true, threadStatus = ThreadListStatus.FAILED, face = ThreadFaceFacts(ThreadFaceFacts.FAILED)) }
        assertEquals(false to false, rows(failed).single { it.botId == "ada" }.let { it.waiting to it.working })
        val runs = failed.copy(activeRunStartedAtMs = 5L)
        assertTrue("A run that goes on is work, whatever failed before it", rows(runs).single { it.botId == "ada" }.working)
        val queued = card("s-ada") { copy(isRunning = true, face = ThreadFaceFacts(ThreadFaceFacts.QUEUED)) }
        assertTrue(rows(queued).single { it.botId == "ada" }.working)
    }

    @Test
    fun onlyTheChatOnScreenIsRead() {
        val cards = arrayOf(card("s-ada") { copy(unreadCount = 1) }, card("chat") { copy(unreadCount = 2) }, card("s-zoe") { copy(unreadCount = 1) })
        assertEquals(listOf(0, 2, 1), rows(*cards, onScreen = "s-ada").map { it.unreadCount })
        assertEquals(listOf(0, 1, 1), rows(*cards, onScreen = "chat").map { it.unreadCount })
    }

    @Test
    fun requestsOfOtherThreadsAreCountedWithoutUsageLimits() {
        val asks = card("w1", "ada") { copy(needsAttention = true) }
        val limited = card("w2", "ada") { copy(needsAttention = true, threadStatus = ThreadListStatus.LIMITED) }
        val archived = card("w3", "ada") { copy(needsAttention = true, isArchived = true) }
        assertEquals(1 to true, rows(asks, limited, archived).single { it.botId == "ada" }.let { it.ownedAsks to it.waiting })
        assertEquals(0 to false, rows(limited, archived).single { it.botId == "ada" }.let { it.ownedAsks to it.waiting })
    }

    @Test
    fun roomsOfTheRustLibrary() {
        assumeTrue("Rooms have no stand-in", DirectCoreUtilityUniFfi.IS_DIRECT_COMPILED)
        RustWave2BotSessionAdapter.create().use { store ->
            store.setHostStateJson("""{"environmentId":"mac","machineLabel":"Mac","isOnline":true}""")
            store.ingestHostFrameJson("mac", """{"type":"bot_roster","bots":[{"botId":"goat","name":"GOAT","role":"main","sessionThreadId":"t1"},{"botId":"ada","name":"Ada","role":"member","sessionThreadId":"t2"}]}""", 0L)
            fun member(thread: String, origin: String, seq: Int) = """{"threadKey":"$thread","origin":"$origin","active":true,"joinedAtSeq":$seq}"""
            val request = """{"boards":[{"environmentId":"mac","boardId":"b","highWater":7,"readSeq":5,"members":[${member("t1", "owner", 1)},${member("t2", "explicit_join", 2)}]}]}"""
            val room = JSONObject(store.listBotRooms(request, 0L).payloadJson).getJSONArray("rooms").getJSONObject(0)
            assertEquals(2 to listOf("goat", "ada"), room.getInt("unreadCount") to room.getJSONArray("faces").objects().map { it.getString("botId") })
        }
    }

    /** The fields ConnectAppsCore reads. The stand-in knows nothing of apps the provider or GOAT has closed, which Kotlin decides itself. */
    @Test
    fun connectApps() {
        val fixture = fixture("connect_apps_projection.json")
        val snapshots = fixture.getJSONObject("snapshots")
        var asked = 0
        for (case in fixture.getJSONArray("cases").objects()) {
            val query = case.optJSONObject("query") ?: JSONObject()
            if (query.length() > 0) continue
            val snapshot = snapshots.optJSONObject(case.optString("snapshot")) ?: continue
            val data = JSONObject(DirectConnectAppsUniFfi.projectConnectAppsJson(snapshot.toString(), "")).getJSONObject("data")
            val expect = case.getJSONObject("expect")
            for (key in listOf("googleAiTransfer", "googleAiTransferUnlistedBot")) expect.optJSONObject(key)?.let { assertEquals("${case.getString("name")} $key", rule(it), rule(data.getJSONObject(key))) }
            for (key in listOf("googleAiTransferPerBot", "googleAiTransferPerProvider")) expect.optJSONObject(key)?.let { all ->
                for (id in all.keys()) assertEquals("${case.getString("name")} $key $id", rule(all.getJSONObject(id)), rule(data.getJSONObject(key).getJSONObject(id)))
            }
            val closed = snapshot.optJSONArray("catalog")?.objects().orEmpty().filter { !it.isNull("unavailableReason") }.map { "app:" + it.getString("id") }
            val items = data.getJSONArray("items").objects().associateBy { it.getString("key") }
            for (key in expect.optJSONObject("itemsByKey")?.keys()?.asSequence().orEmpty()) {
                val item = expect.getJSONObject("itemsByKey").getJSONObject(key)
                if (!item.has("needsReauth") || key in closed || key !in items) continue
                asked++
                assertEquals("${case.getString("name")} $key", item.getBoolean("needsReauth") to item.getString("state"), items.getValue(key).let { it.getBoolean("needsReauth") to it.getString("state") })
            }
        }
        assertTrue("$asked apps", asked >= 6)
    }

    private fun rule(state: JSONObject): List<Any?> {
        val fingerprint = if (state.isNull("fingerprint")) null else state.getJSONObject("fingerprint")
        fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)
        return listOf(
            state.getString("policy"), fingerprint?.text("hostFingerprint"), fingerprint?.text("providerId"), state.text("providerInstanceId"), state.text("reason"),
            state.getBoolean("canAttestPaidGeminiKey"), state.getBoolean("paidGeminiKeyAttested"),
        )
    }
}
