package si.goat.mobile.core

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectCrossThreadUniFfi
import si.goat.mobile.core.ffi.RustAddressableBot
import si.goat.mobile.core.ffi.RustComposerContextRecordKind
import si.goat.mobile.core.ffi.RustCrossThreadFeedEntry
import si.goat.mobile.core.ffi.RustFeedThreadName
import si.goat.mobile.core.ffi.RustTurnThreadItemInput
import si.goat.mobile.core.ffi.RustTypedBotAddress

/**
 * The golden vectors of goat2-client-core for messages between threads. With the Rust library in the build they check the bindings.
 * Without it they hold the stand-ins of src/uniffiStub to the same answers.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CrossThreadGoldenVectorsTest {
    private fun fixture(name: String): JSONObject = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-core/tests/fixtures/$name") }.first { it.isFile }.let { JSONObject(it.readText()) }

    private fun JSONArray.objects() = List(length(), ::getJSONObject)
    private fun JSONArray.strings() = List(length()) { if (isNull(it)) null else getString(it) }
    private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)

    private fun replay(file: String, section: String, atLeast: Int, check: (name: String, input: JSONObject, case: JSONObject) -> Unit) {
        val cases = fixture(file).getJSONObject("sections").getJSONArray(section).objects()
        assertEquals("$section has cases", true, cases.size >= atLeast)
        cases.forEach { check(it.getString("name"), it.getJSONObject("input"), it) }
    }

    private fun JSONObject.json(key: String) = when (val value = opt(key)) {
        null, JSONObject.NULL -> null
        is String -> JSONObject.quote(value)
        else -> value.toString()
    }

    private fun feed(input: JSONObject) = input.getJSONArray("entries").objects().map { entry ->
        if (entry.getString("type") == "hostMessage") return@map RustCrossThreadFeedEntry.HostMessage(entry.getString("value"))
        val v = entry.getJSONObject("value")
        if (entry.getString("type") == "name") {
            return@map RustCrossThreadFeedEntry.Name(
                RustFeedThreadName(v.getString("threadId"), v.text("title"), v.text("host"), v.text("nodeId"), v.optBoolean("isSenderLabel")),
            )
        }
        RustCrossThreadFeedEntry.Item(
            RustTurnThreadItemInput(
                runId = v.text("runId"), itemId = v.getString("itemId"), itemType = v.getString("itemType"), status = v.text("status"),
                toolName = v.text("toolName"), inputJson = v.json("input"), outputJson = v.json("output"), outputOmitted = v.optBoolean("outputOmitted"),
                targetThreadId = v.text("targetThreadId"), title = v.text("title"), targetModel = v.text("targetModel"),
                targetProviderInstanceId = v.text("targetProviderInstanceId"), targetMachineName = v.text("targetMachineName"),
                targetMachineNodeId = v.text("targetMachineNodeId"), launchedVia = v.text("launchedVia"),
            ),
        )
    }

    @Test
    fun cards() = replay("cross-thread.json", "turnThreadTargets", 25) { name, input, case ->
        val expect = (case.optJSONArray("rustExpect") ?: case.getJSONArray("expect")).objects().map { card ->
            listOf(
                card.getString("runId"), card.getString("threadId"), card.text("title"), card.getString("via"), card.text("host"), card.text("nodeId"),
                card.getBoolean("placed"), card.text("sourceItemId"), card.text("targetBotId"), card.text("targetBotName"),
                card.getBoolean("targetIsBot"), card.text("messagePreview"),
            )
        }
        val cards = DirectCrossThreadUniFfi.collectCrossThreadTargets(feed(input)).map {
            listOf(
                it.runId, it.threadId, it.title, it.via.name.lowercase(), it.host, it.nodeId, it.placed, it.sourceItemId, it.targetBotId, it.targetBotName,
                it.targetIsBot, it.messagePreview,
            )
        }
        assertEquals(name, expect, cards)
    }

    @Test
    fun aCreatedThreadKeepsItsModelAndHowItWasLaunched() {
        val item = RustTurnThreadItemInput(
            runId = "r", itemId = "i", itemType = "thread_created", outputOmitted = false, targetThreadId = "t", targetModel = "gpt-6",
            targetProviderInstanceId = "codex", launchedVia = "delegate_task",
        )
        val card = DirectCrossThreadUniFfi.collectCrossThreadTargets(listOf(RustCrossThreadFeedEntry.Item(item))).single()
        assertEquals(listOf("gpt-6", "codex", true), listOf(card.modelLabel, card.providerLabel, card.isSubagent))
    }

    @Test
    fun titles() = replay("cross-thread.json", "feedThreadTitles", 11) { name, input, case ->
        val index = DirectCrossThreadUniFfi.feedThreadTitles(feed(input))
        val answers = input.getJSONArray("asks").objects().map { index.titleOf(it.getString("threadId"), it.text("host"), it.text("nodeId")) }
        assertEquals(name, case.getJSONArray("expect").strings(), answers)
    }

    @Test
    fun koreanAddresses() = replay("cross-thread.json", "koreanAddress", 27) { name, input, case ->
        val expect = case.optJSONObject("expect")?.let { it.getString("name") to it.getString("particle") }
        assertEquals(name, expect, DirectCrossThreadUniFfi.koreanAddress(input.getString("text"))?.let { it.name to it.particle })
    }

    @Test
    fun aliases() = replay("cross-thread.json", "botMentionAliases", 8) { name, input, case ->
        val answer = DirectCrossThreadUniFfi.botMentionAliases(input.getString("query"), input.getString("name"), input.getString("botId"))
        assertEquals(name, case.getJSONArray("expect").strings(), answer)
    }

    @Test
    fun typedAddresses() = replay("native-rules.json", "typedBotAddress", 40) { name, input, case ->
        val bots = input.getJSONArray("bots").objects().map { RustAddressableBot(it.getString("botId"), it.getString("name")) }
        val others = input.getJSONArray("otherNames").strings().filterNotNull()
        val expect = case.getJSONObject("expect").let {
            when (it.getString("type")) {
                "bot" -> RustTypedBotAddress.Bot(it.getString("botId"), it.getString("name"), it.getString("text"))
                "unknown" -> RustTypedBotAddress.Unknown(it.getString("handle"))
                "ambiguous" -> RustTypedBotAddress.Ambiguous(it.getString("handle"))
                else -> RustTypedBotAddress.StayInChat
            }
        }
        assertEquals(name, expect, DirectCrossThreadUniFfi.readTypedBotAddress(input.getString("text"), bots, input.text("currentBotId"), others))
    }

    // The cases of crates/goat2-client-ffi/tests/cross_thread_ffi.rs that no vector file has.

    @Test
    fun handlesAndRecords() {
        val bots = listOf(RustAddressableBot("env::main", "GOAT"), RustAddressableBot("env::a", "Ops"), RustAddressableBot("env::b", "Ops"))
        assertEquals("env::main", DirectCrossThreadUniFfi.findAddressedBot("@goat한테", bots)?.botId)
        assertNull("Two bots have the name", DirectCrossThreadUniFfi.findAddressedBot("@Ops", bots))
        assertEquals("Ops-Night", DirectCrossThreadUniFfi.formatBotHandle("Ops Night", "ops"))

        val recipient = DirectCrossThreadUniFfi.botRecipientContextRecord("env::main", "GOAT")
        assertEquals(
            listOf(RustComposerContextRecordKind.BOT, "bot-target", "main", "GOAT", true),
            listOf(recipient.kind, recipient.mentionId, recipient.primaryId, recipient.label, recipient.alwaysAttach),
        )
        val chat = DirectCrossThreadUniFfi.botChatContextRecord("env::ops", "Ops", "thr_ops")
        assertEquals(
            listOf(RustComposerContextRecordKind.THREAD, "thr_thr_ops", "thr_ops", "Ops", "ops", "Ops", false),
            listOf(chat.kind, chat.mentionId, chat.primaryId, chat.label, chat.botId, chat.botName, chat.alwaysAttach),
        )
    }
}
