package si.goat.mobile.features.bots.chat

import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.ffi.DirectReplyArtifactsUniFfi
import si.goat.mobile.core.ffi.RustReplyArtifactCard
import si.goat.mobile.core.ffi.RustReplyArtifactEntry
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.threads.ThreadDetailSnapshot

/** An artifact a bot made or linked stands as a card under the reply, also when the reply is long and folded. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotReplyArtifactTest {
    private val artifact = "art_6a9f8182af4c420dad47c960ae206bd1"

    @After
    fun clear() = ThreadLogNotes.forget("thr")

    private fun line(seq: Long, type: String, vararg fields: Pair<String, Any?>) = JSONObject()
        .put("seq", seq).put("at", "2026-12-26T07:03:${10 + seq}Z").put("type", type).also { fields.forEach { (key, value) -> it.put(key, value) } }

    private fun called(seq: Long, path: String) = line(
        seq, "item.completed", "runId" to "r",
        "item" to JSONObject().put("id", "tool-$seq").put("type", "dynamic_tool").put("status", "completed").put("toolName", "goat.goat_call")
            .put("input", JSONObject().put("path", path)).put("outputOmitted", true)
            .put("outputMeta", JSONObject().put("artifact", JSONObject().put("artifactId", artifact).put("version", 1).put("kind", "markdown").put("title", "블루프린트 (1~13번)"))),
    )

    private fun said(seq: Long, text: String) = line(
        seq, "item.completed", "runId" to "r",
        "item" to JSONObject().put("id", "said-$seq").put("messageId", "said-$seq").put("type", "assistant_message").put("text", text)
            .put("streaming", false).put("phase", "final_answer"),
    )

    private fun entries(vararg lines: JSONObject): List<GoatBotEntry> {
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge = FakeNativeClientBridge())
        ThreadLogNotes.record("thr", lines.toList(), isPage = true)
        val page = LiveGoatCoreClientProjections.parseThreadPage(JSONObject().put("threadId", "thr").put("lines", JSONArray(lines.toList())).toString())
        client.runtime.threadFlows["env::thr"] = MutableStateFlow(
            ThreadDetailSnapshot(threadId = "env::thr", title = "GOAT", environmentName = "Mac", modelLabel = "", isStreaming = false, items = page.items),
        )
        return LiveGoatBotFullSupport.projectEntries("env::thr", "thr", client.runtime, mutableListOf())
            .filter { it is GoatBotEntry.Bot || it is GoatBotEntry.Artifact }
    }

    private val longReply = "마스터 아티팩트를 완성했습니다.\n\n### 1. 아티팩트\n아래 아티팩트에서 보실 수 있습니다.\n" +
        "- [블루프린트](goat-artifact://v1/$artifact?host=node-1)\n\n---\n\n" + "구조 설명이 이어집니다.\n".repeat(40)

    @Test
    fun aFoldedReplyKeepsItsArtifactInARowBelowIt() {
        assertTrue(isLongGoatBotReply(longReply))
        val entries = entries(called(1, "artifact.create"), said(2, longReply))
        assertEquals(listOf(true, false), entries.map { it is GoatBotEntry.Bot })
        val card = entries[1] as GoatBotEntry.Artifact
        assertEquals(listOf(artifact, "블루프린트 (1~13번)", "markdown", 1, null), listOf(card.artifactId, card.title, card.kind, card.version, card.host))
        assertEquals("the timeline sorts by time and must keep it there", entries[0].createdAtMillis, card.createdAtMillis)
    }

    /** Files whose words are hidden are a reply too, so the card of the run stands under them, as on iPhone. */
    @Test
    fun aReplyOfOnlyFilesKeepsTheArtifactOfItsRunBelowIt() {
        val files = said(2, "NO_REPLY")
        files.getJSONObject("item").put("attachments", JSONArray(listOf(
            JSONObject().put("type", "file").put("id", "att_1").put("name", "a.docx").put("mimeType", "application/octet-stream").put("sizeBytes", 3),
        )))
        val entries = entries(called(1, "artifact.create"), files)
        val reply = entries[0] as GoatBotEntry.Bot
        assertEquals("" to listOf("a.docx"), reply.text to reply.attachments.map { it.name })
        assertEquals(artifact, (entries[1] as GoatBotEntry.Artifact).artifactId)

        val rows = goatBotShownRows(
            listOf(
                GoatBotChatRow.Item(reply, GoatBotGroupPosition.FIRST, showReceipt = false),
                GoatBotChatRow.Item(entries[1], GoatBotGroupPosition.LAST, showReceipt = false),
            ),
        ) { false }.map { it as GoatBotChatRow.Item }
        assertEquals("the time stands once, under the card", listOf(false to null, false to reply), rows.map { it.hasFooter to it.footerReply })
    }

    @Test
    fun readingOrDeletingAnArtifactGivesNoCard() {
        assertEquals(1, entries(called(1, "artifact.read"), called(2, "artifact.delete"), said(3, "Done.")).size)
    }

    @Test
    fun aLinkToAnotherComputerKeepsThatComputer() {
        val href = "goat-artifact://v1/$artifact?version=3&host=peer-b"
        assertEquals(href, (entries(said(1, "[Plan]($href)"))[1] as GoatBotEntry.Artifact).linkHref)
    }

    @Test
    fun aCardLearnsThatItsArtifactIsGone() = runBlocking {
        var error = HostCallError(code = HostCallError.NOT_CONNECTED)
        val host = object : GoatRichContentHost {
            override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> = HostCallResult.Failure(error)
        }
        BotArtifactStates.read(host, "env", artifact)
        assertEquals("a computer that does not answer says nothing about the artifact", null, BotArtifactStates[artifact])
        error = HostCallError(code = "not_found")
        BotArtifactStates.read(host, "env", artifact)
        assertEquals(BotArtifactState.GONE, BotArtifactStates[artifact])
    }

    /** With the Rust library in the build this checks the bindings. Without it, it holds the stand-in of src/uniffiStub to the same answers. */
    @Test
    fun theCoreVectors() {
        val file = generateSequence(File("").absoluteFile) { it.parentFile }
            .map { File(it, "crates/goat2-client-core/tests/fixtures/reply-artifacts.json") }.first(File::isFile)
        fun JSONArray.objects() = List(length(), ::getJSONObject)
        fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)
        val cases = JSONObject(file.readText()).getJSONArray("cases").objects()
        assertTrue(cases.isNotEmpty())
        for (case in cases) {
            val entries = case.getJSONArray("entries").objects().map {
                if (it.getString("type") == "reply") {
                    RustReplyArtifactEntry.Reply(it.getString("id"), it.text("runId"), it.getString("markdown"))
                } else {
                    RustReplyArtifactEntry.Call(it.getString("id"), it.text("runId"), it.getString("toolName"), it.getString("input"), it.getString("output"))
                }
            }
            val cards = case.getJSONArray("cards").objects().map {
                val version = if (it.isNull("version")) null else it.getInt("version")
                RustReplyArtifactCard(it.getString("anchorId"), it.getString("artifactId"), it.text("title"), it.text("kind"), version, it.text("host"))
            }
            assertEquals(case.getString("name"), cards, DirectReplyArtifactsUniFfi.place(entries))
        }
    }
}
