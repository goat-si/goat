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

/** Artifacts of a bot reply follow the shared core vectors, stay on their computer, and show when they are gone. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotReplyArtifactTest {
    private val artifact = "art_6a9f8182af4c420dad47c960ae206bd1"

    @After
    fun clear() = ThreadLogNotes.forget("thr")

    private fun line(seq: Long, type: String, vararg fields: Pair<String, Any?>) = JSONObject()
        .put("seq", seq).put("at", "2026-12-26T07:03:${10 + seq}Z").put("type", type).also { fields.forEach { (key, value) -> it.put(key, value) } }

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
