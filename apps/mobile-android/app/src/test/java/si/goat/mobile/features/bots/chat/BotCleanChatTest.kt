package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.rpc.BotAnsweredRuns
import si.goat.mobile.core.rpc.LeafDirectives
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.threads.ThreadDetailSnapshot

/** A bot chat shows what the bot says to the person: no notes to itself, no engine directives, no "Sent." after its answer. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotCleanChatTest {
    private val leak = "::browser-complete{title=\"Checked browser availability only\"}"

    @Before
    @After
    fun clear() = ThreadLogNotes.forget("thr")

    private fun line(seq: Long, type: String, vararg fields: Pair<String, Any?>) = JSONObject()
        .put("seq", seq).put("at", "2026-12-25T02:54:${10 + seq}Z").put("type", type).also { fields.forEach { (key, value) -> it.put(key, value) } }

    private fun asked(seq: Long, id: String) =
        line(seq, "input.accepted", "inputId" to id, "from" to JSONObject().put("kind", "user"), "text" to "Question $id", "clientRequestId" to "c-$id")

    private fun started(seq: Long, vararg ids: String) = line(seq, "run.started", "runId" to "r", "inputIds" to JSONArray(ids.toList()))
    private fun steered(seq: Long, id: String) = line(seq, "input.delivered", "runId" to "r", "inputId" to id, "as" to "steer", "outcome" to "accepted")
    private fun told(seq: Long, text: String, kind: String = "result") =
        line(seq, "user.notified", "runId" to "r", "kind" to kind, "source" to "session", "text" to text)

    private fun said(seq: Long, id: String, text: String, phase: String? = null) = line(
        seq, "item.completed", "runId" to "r",
        "item" to JSONObject().put("id", id).put("messageId", id).put("type", "assistant_message").put("text", text).put("streaming", false).put("phase", phase),
    )

    private fun page(vararg lines: JSONObject) =
        LiveGoatCoreClientProjections.parseThreadPage(JSONObject().put("threadId", "thr").put("lines", JSONArray(lines.toList())).toString())

    private fun JSONObject.with(vararg files: String) = also {
        getJSONObject("item").put("attachments", JSONArray(files.map { name ->
            JSONObject().put("type", "file").put("id", "att-$name").put("name", name).put("mimeType", "application/octet-stream").put("sizeBytes", 112_640)
        }))
    }

    private fun shown(streaming: String = "", vararg lines: JSONObject): List<String> = entries(streaming, *lines).map { it.text }

    private fun entries(streaming: String = "", vararg lines: JSONObject): List<GoatBotEntry.Bot> {
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge = FakeNativeClientBridge())
        val key = "env::thr"
        // The app reads a bot's page twice.
        ThreadLogNotes.record("thr", lines.toList(), isPage = true)
        val items = page(*lines).items
        ThreadLogNotes.record("thr", lines.toList(), isPage = true)
        client.runtime.threadFlows[key] = MutableStateFlow(
            ThreadDetailSnapshot(threadId = key, title = "GOAT", environmentName = "Mac", modelLabel = "", isStreaming = true, items = items),
        )
        client.runtime.streamingDeltaFlows[key] = MutableStateFlow(streaming)
        val base = LiveGoatBotFullSupport.projectEntries(key, "thr", client.runtime, mutableListOf())
            .filterIsInstance<GoatBotEntry.Bot>()
        val tail = LiveGoatBotFullSupport.buildStreamingBotEntry("thr", streaming, 1_000L)
        return if (tail != null) base + tail else base
    }

    /** Owner report 2026-12-26: files such as docx and hwp did not show under the bot's message. */
    @Test
    fun filesOfAReplyComeWithItAlsoWhenItsWordsAreHidden() {
        val hwp = "3. 팀 서약서_작성본.hwp"
        val reply = entries("", asked(1, "a"), started(2, "a"), said(3, "e", "Here it is.").with(hwp, "data.zzz")).single()
        assertEquals("Here it is.", reply.text)
        assertEquals(listOf(hwp, "data.zzz"), reply.attachments.map { it.name })
        assertEquals(112_640L, reply.attachments.first().sizeBytes)

        val told = entries("", asked(1, "a"), started(2, "a"), told(3, "Here it is."), said(4, "e", "Sent.").with(hwp))
        assertEquals(listOf("Here it is.", ""), told.map { it.text })
        assertEquals(listOf(hwp), told.last().attachments.map { it.name })

        val silent = entries("", started(1), said(2, "e", "NO_REPLY", "final_answer").with(hwp)).single()
        assertEquals("" to listOf(hwp), silent.text to silent.attachments.map { it.name })
    }

    @Test
    fun notesAndDirectivesNeverShow() {
        assertEquals(
            emptyList<String>(),
            shown("::browser-comp", asked(1, "a"), started(2, "a"), said(3, "n1", leak, "commentary"), said(4, "n2", "Looking.", "commentary"), said(5, "n3", "It is", "partial_answer"), said(6, "n4", leak)),
        )
    }

    @Test
    fun aHeartbeatThatEndsSilentlyShowsNothing() {
        assertEquals(
            emptyList<String>(),
            shown("", started(1), said(2, "n", "Reading the readable journal for the remaining window.", "commentary"), said(3, "e", "NO_REPLY", "final_answer")),
        )
    }

    @Test
    fun answersTemplatesAndFencedCodeStay() {
        val template = "::artifact-template{skill_name=\"artifact-template-x\"}"
        val fenced = "```\n$leak\n```"
        assertEquals(
            listOf("Yes.", "It is free.", template, fenced, "Done."),
            shown("", asked(1, "a"), started(2, "a"), said(3, "1", "Yes.", "final_answer"), said(4, "2", "It is free."), said(5, "3", template), said(6, "4", fenced), said(7, "5", "Done.\n$leak")),
        )
    }

    @Test
    fun theAckMadeFromAHiddenNoteStays() {
        assertEquals(listOf("Let me look."), shown("", asked(1, "a"), started(2, "a"), said(3, "n", "Let me look.", "commentary"), told(4, "Let me look.", "ack")))
    }

    @Test
    fun theEndOfAnAnsweredTurnIsHiddenAlsoWhileItIsWritten() {
        val lines = arrayOf(asked(1, "a"), started(2, "a"), told(3, "Three cafes."))
        assertEquals(listOf("Three cafes."), shown("Sen", *lines))
        assertEquals(listOf("Three cafes."), shown("", *lines, said(4, "e", "Sent.")))
    }

    @Test
    fun oneResultReadTwiceAnswersOneMessage() {
        val lines = arrayOf(asked(1, "a"), started(2, "a"), asked(3, "b"), steered(4, "b"), told(5, "By car."), said(6, "e", "The report is ready."))
        assertEquals(listOf("By car.", "The report is ready."), shown("", *lines))
        assertEquals(listOf("By car.", "The report is ready.", "And"), shown("And", *lines))
    }

    @Test
    fun aHoleOrALatePageHidesNoAnswer() {
        val end = said(9, "e", "The report is ready.")
        ThreadLogNotes.record("thr", listOf(asked(1, "a"), started(2, "a"), told(3, "By car.")), isPage = true)
        ThreadLogNotes.record("thr", listOf(end), isPage = true)
        assertEquals("a steer can be in the hole", false, BotAnsweredRuns.hides("thr", "r", "e"))
        ThreadLogNotes.record("thr", listOf(asked(4, "b"), steered(5, "b"), line(8, "goal.updated")), isPage = true)
        assertEquals("the steer has no answer yet", false, BotAnsweredRuns.hides("thr", "r", "e"))
        ThreadLogNotes.record("thr", listOf(told(6, "Two of them."), line(7, "goal.updated")), isPage = true)
        assertEquals(true, BotAnsweredRuns.hides("thr", "r", "e"))
        assertEquals("another run can use the id again", false, BotAnsweredRuns.hides("thr", "r2", "e"))
    }

    @Test
    fun aReplyOfOnlyFilesCanHoldTheTimeOfItsGroup() {
        val file = GoatBotUserAttachment(id = "f", name = "3. 팀 서약서.hwp")
        fun rows(vararg entries: GoatBotEntry.Bot) = goatBotShownRows(
            entries.mapIndexed { at, entry ->
                val position = if (entries.size == 1) GoatBotGroupPosition.SINGLE else if (at == 0) GoatBotGroupPosition.FIRST else GoatBotGroupPosition.LAST
                GoatBotChatRow.Item(entry, position, showReceipt = false)
            },
        ) { false }.map { (it as GoatBotChatRow.Item).hasFooter }
        val words = GoatBotEntry.Bot(id = "a", text = "Done.", createdAtMillis = 1)
        val files = GoatBotEntry.Bot(id = "b", text = "", createdAtMillis = 2, attachments = listOf(file))
        assertEquals(listOf(true), rows(files))
        assertEquals(listOf(false, true), rows(words, files))
    }

    /** The vectors of crates/goat2-contracts/tests/fixtures/leaf-directives.json, where the text changes. */
    @Test
    fun directiveLinesComeOff() {
        for ((text, clean) in listOf(leak to "", "Done.\n::x{}" to "Done.", "~~~md\n::x{}\n```\n::x{}\n~~~\n::x{}\nEnd." to "~~~md\n::x{}\n```\n::x{}\n~~~\nEnd.", "One.\r\n::x{}\r\nTwo." to "One.\r\nTwo.")) {
            assertEquals(clean, LeafDirectives.strip(text, streaming = false))
        }
        for (text in listOf("    ::x{}", "Use ::x{} here.", "::x{} is a directive.", "::X{}", ":::x{}", "::x", "- ::x{}", "std::vec{}")) {
            assertEquals(text, LeafDirectives.strip(text, streaming = false))
        }
        for ((text, clean) in listOf("Done.\n:" to "Done.", "Done.\n::brow" to "Done.", "Done.\n::x{t=\"a" to "Done.", "::artifact-template{skill" to "::artifact-template{skill", "```\n::brow" to "```\n::brow")) {
            assertEquals(clean, LeafDirectives.strip(text, streaming = true))
        }
    }
}
