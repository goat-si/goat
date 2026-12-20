package si.goat.mobile.ui.features.thread

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.threads.matchesInlineApp
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.threads.openQuestions
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadLiveProjectionTest {
    @Test fun liveRequestsLeaveTheFeedAndCarryQuestionIdentityAndOptions() {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage("""
            {"lines":[
              {"type":"request.opened","requestId":"q","kind":"question","dismissible":true,
               "questions":[{"id":"a","header":"Pick","question":"Choose","multiSelect":true,
               "options":[{"value":"v","label":"Alpha","description":"First"}]},
               {"id":"b","question":"More?"}]},
              {"type":"request.opened","requestId":"p","kind":"approval","summary":"Approve edit",
               "item":{"requestKind":"file-change","options":[{"decision":"decline","label":"Skip"}]}}
            ]}
        """.trimIndent())
        val snapshot = ThreadDetailSnapshot("t", "Test", "Remote", "", false, page.items)
        val request = snapshot.openQuestions().single()
        assertEquals(listOf("a", "b"), request.questions.map { it.id })
        assertTrue(request.dismissible && request.questions.first().multiSelect)
        assertEquals("v", request.questions.first().options.single().value)
        assertEquals("Skip", resolveApprovalPresentation(snapshot.openApprovals().single()).options.single().label)
        assertTrue(ThreadFeedSourceResolver.resolve(null, snapshot.items, false).entries.isEmpty())
    }

    @Test fun liveReasoningAndShellWorkFoldUnderTheirOwnTurnAndPreserveAttachments() {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage("""
            {"lines":[
              {"type":"run.started","runId":"r","createdAtMs":1000},
              {"type":"item.completed","runId":"r","item":{"type":"user_message","id":"u","text":"Test"}},
              {"type":"item.completed","runId":"r","item":{"type":"reasoning","id":"work","text":"First"}},
              {"type":"item.completed","runId":"r","item":{"type":"command_execution","id":"cmd","input":"test"}},
              {"type":"item.completed","runId":"r","item":{"type":"assistant_message","id":"a","text":"Done",
                "attachments":[{"id":"image","type":"image","name":"photo.jpg","mimeType":"image/jpeg","sizeBytes":99}]}},
              {"type":"run.finished","runId":"r","createdAtMs":13000}
            ]}
        """.trimIndent())
        val snapshot = ThreadDetailSnapshot("t", "Test", "Remote", "", false, page.items, runBoundaries = page.runBoundaries)
        val source = ThreadFeedSourceResolver.resolve(snapshot)
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        assertEquals("Worked for 12s", rows.filterIsInstance<ThreadFeedRow.RunFold>().single().fold.label)
        val reply = rows.filterIsInstance<ThreadFeedRow.Message>().last()
        assertEquals("r", reply.message.runId)
        assertEquals("image/jpeg", reply.message.item.attachments.single().mimeType)
        assertTrue(reply.showsAssistantMeta)
        val open = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure(folds = setOf("r")))
        assertEquals("Ran 1 command", open.filterIsInstance<ThreadFeedRow.WorkGroup>().single().summary)
    }

    @Test fun toolArtifactsKeepLatestVersionAndMcpAppsRequireMatchingTool() {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage("""
            {"lines":[
              {"type":"item.completed","runId":"r","item":{"id":"x","type":"dynamic_tool",
                "toolName":"goat_artifact_create","status":"completed",
                "output":{"artifact":{"artifactId":"art_report","version":2,"title":"Report"}}}},
              {"type":"item.completed","runId":"r","item":{"id":"y","type":"dynamic_tool",
                "toolName":"goat_call","input":{"path":"artifact.update"},"status":"completed",
                "output":{"status":"ok","value":{"artifact":{"artifactId":"art_report","version":3}}}}},
              {"type":"item.completed","runId":"r","item":{"id":"z","type":"dynamic_tool",
                "toolName":"demo.widget","status":"completed","output":{"goatMcpApp":{
                "attachmentId":"a","server":"demo","tool":"widget","resourceUri":"ui://demo"}}}},
              {"type":"item.completed","runId":"r","item":{"id":"reply","type":"assistant_message","text":"Done"}}
            ]}
        """.trimIndent())
        val result = ThreadFeedPresenter.rows(
            ThreadFeedSourceResolver.resolve(null, page.items, false), ThreadFeedDisclosure(),
        )
        val reply = result.filterIsInstance<ThreadFeedRow.Message>().single()
        assertEquals(listOf(TurnArtifactTarget("art_report", "art_report", "Report", 3)), reply.message.item.artifacts)
        assertEquals("z", result.filterIsInstance<ThreadFeedRow.McpApp>().single().itemId)
        val wrong = org.json.JSONObject("""{"goatMcpApp":{"server":"demo","tool":"widget",
            "attachmentId":"a","resourceUri":"ui://demo"}}""")
        assertFalse(wrong.matchesInlineApp("other.widget"))
    }
}
