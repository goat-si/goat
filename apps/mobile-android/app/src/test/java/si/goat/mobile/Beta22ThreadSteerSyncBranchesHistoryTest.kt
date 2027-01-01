package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustHistoryBackfillApplyResult
import si.goat.mobile.core.ffi.RustHistoryBackfillCommand
import si.goat.mobile.core.ffi.RustReplayGap
import si.goat.mobile.core.ffi.RustThreadBackfillState
import si.goat.mobile.core.ffi.RustThreadSessionBinding
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadRefresher
import si.goat.mobile.features.threads.detail.ThreadReplayGap
import si.goat.mobile.features.threads.detail.ThreadReplayGapFiller
import si.goat.mobile.features.threads.detail.ThreadSyncStore
import si.goat.mobile.features.threads.detail.isDeliveryUnconfirmed
import si.goat.mobile.features.threads.detail.withBareThreadId
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.navigation.GoatThreadRef

/** Android Beta .22 lane B22-A5: catching up after an absence, refresh, and where a steer sits. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta22threadsteer"])
class Beta22ThreadSteerSyncBranchesHistoryTest : Beta22ThreadSteerSyncHarness() {
    @Test
    fun ts10_theHeaderSaysSyncingOverSavedMessages() {
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val loading = ThreadSyncStore.launchTracked(scope, key) { awaitCancellation() }
        try {
            mounted(HostClient()) {
                idle() // Beta .24: only a load of more than 800 ms is worth a word.
                assertNotNull("Syncing messages… never shows in ${shown()}", findContaining("Syncing messages…"))
            }
        } finally {
            scope.cancel()
        }
        assertTrue(loading.isCancelled)
        assertFalse("A load that ended must clear the notice", ThreadSyncStore.isSyncing(key))
    }

    @Test
    fun ts11_refreshDialsAgainWhenTheComputerIsSilent() = runTest(UnconfinedTestDispatcher()) {
        // The computer restarted: the old connection still counts as online and never answers.
        val dead = HostClient(online = true, answer = { awaitCancellation() })
        assertEquals(CoreActionResult.Accepted, ThreadRefresher(dead, key).refresh())
        assertEquals(listOf("disconnect", "reconnect"), dead.connection)

        val offline = HostClient(online = false)
        assertEquals(CoreActionResult.Accepted, ThreadRefresher(offline, key).refresh())
        assertEquals(listOf("reconnect"), offline.connection)

        val healthy = HostClient(online = true)
        assertEquals(CoreActionResult.Accepted, ThreadRefresher(healthy, key).refresh())
        assertEquals("A working connection is kept", emptyList<String>(), healthy.connection)

        val gone = HostClient(online = false, comesBack = false)
        assertTrue("A computer that stays away must be told", ThreadRefresher(gone, key).refresh() is CoreActionResult.Unavailable)
    }

    @Test
    fun ts11_aRefreshKeepsWhatOtherScreensSubscribedTo() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        assertTrue(client.runtime.subscribeOnHost("terminal:t1", HUB, "subscribe_terminal", JSONObject().put("terminalId", "t1")))
        client.observeThread(HostScopedThreadId.format(HUB, "thr-1"))
        val before = bridge.openedManagedSockets.count { it.first == HUB }

        // The bridge records requests and never answers, like a computer that restarted under an open connection.
        val refresher = ThreadRefresher(client, HostScopedThreadId.format(HUB, "thr-1"), answerTimeoutMs = 50, connectTimeoutMs = 50, syncTimeoutMs = 50)
        assertTrue(refresher.refresh() is CoreActionResult.Unavailable)
        assertEquals("A new connection must be dialled", before + 1, bridge.openedManagedSockets.count { it.first == HUB })

        bridge.sentSubscriptions.clear()
        connect(bridge, epoch = 2)
        // Beta .24: a thread follows live once its page came or, as here, failed. The body has to suspend for the load to start.
        delay(61_000)
        val scopes = bridge.sentSubscriptions.map { it.scopeId }
        assertTrue("The terminal stayed dead: $scopes", "terminal:t1" in scopes)
        assertTrue("The thread stayed dead: $scopes", scopes.any { it.endsWith("thr-1") })
    }

    @Test
    fun ts11_aRefreshWaitsForTheMessages() = runTest(UnconfinedTestDispatcher()) {
        // The load is counted before it starts, so waiting for the end cannot finish too early.
        val gate = CompletableDeferred<Unit>()
        ThreadSyncStore.launchTracked(kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.test.StandardTestDispatcher(testScheduler)), key) { gate.await() }
        assertTrue(ThreadSyncStore.isSyncing(key))
        gate.complete(Unit)
        testScheduler.advanceUntilIdle()
        assertFalse(ThreadSyncStore.isSyncing(key))
    }

    @Test
    fun ts12_anUnconfirmedMessageOffersCheckResendAndDiscard() {
        // Every reason outbox_delivery/dispatch.rs and snapshot.rs write when nobody knows whether the message arrived.
        fun waiting(reason: String) = OutboxMessageItem("e1", key, "Hello there", errorReason = reason, status = OutboxStatus.FAILED)
        for (reason in listOf(
            "socket generation advanced before delivery ack", "in-flight delivery lease expired before ack", "process restarted before delivery ack",
            "in-flight delivery cancelled before ack", "socket disconnected after max delivery attempts exhausted",
        )) assertTrue(reason, isDeliveryUnconfirmed(waiting(reason)))
        assertFalse(isDeliveryUnconfirmed(waiting("Attachment upload failed. Retry to send this message.")))
        val item = waiting("socket reconnected before delivery ack")
        val client = HostClient(thread = snapshot(outbox = listOf(item)))
        mounted(client) {
            assertNull("Internal text must not reach the person", findContaining("before delivery ack"))
            for (label in listOf("Check", "Resend", "Discard")) assertNotNull(label, find(label))
        }
    }

    @Test
    fun ts13_aLongAbsenceFillsTheGapThroughTheClientThatOwnsIt() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val asked = mutableListOf<String>()
        var parts = 2
        // The Rust session: it issues the request ids, takes only answers to those, and closes the gap after two parts.
        val session = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(RustThreadSessionBinding::class.java)) { _, method, args ->
            fun state(gap: Boolean) = RustThreadBackfillState(HUB, "thr-1", "e", 500L, if (gap) RustReplayGap(11L, 500L, 490L, "e", 500L) else null, null, null, gap)
            when (method.name) {
                "replayGapState", "applyThreadCaughtUpJson" -> state(gap = parts > 0)
                "beginHistoryBackfill" -> (args[2] as String).let { id ->
                    asked += id
                    RustHistoryBackfillCommand(id, "thr-1", null, 11L, 500L, args[4] as Int, null, """{"type":"history_backfill","reqId":"$id"}""")
                }
                "applyHistoryBackfillJson" -> {
                    val id = JSONObject(args[1] as String).optString("reqId")
                    val applied = id in asked
                    if (applied) parts -= 1
                    RustHistoryBackfillApplyResult(applied, "thr-1", id, if (applied) 1 else 0, parts > 0, null, null, parts > 0)
                }
                "openThreadSession", "closeThreadSession", "failHistoryBackfill", "clearReplayGap" -> true
                else -> null
            }
        } as RustThreadSessionBinding
        client.runtime.frames.setThreadSessionForTests(session)
        val filling = launch {
            ThreadReplayGapFiller.fill(client.runtime, HostScopedThreadId.format(HUB, "thr-1"), ThreadReplayGap(11, 500))
        }
        for (seq in listOf(300, 11)) {
            val socket = client.runtime.attachedSockets.getValue(HUB).socketId
            assertTrue("Nothing asked for the next part", bridge.sentRawTextFrames.any { it.second.contains(asked.last()) })
            client.runtime.frames.handleInboundFrame(HUB, socket, """{"type":"history_backfill","reqId":"${asked.last()}","threadId":"thr-1","hasMore":true,"lines":[
                {"seq":$seq,"type":"input.accepted","inputId":"in-$seq","mode":"followup","from":{"kind":"user"},"text":"Missed $seq"}]}""")
        }
        filling.join()
        assertEquals(0, parts)
        val texts = client.observeThread(HostScopedThreadId.format(HUB, "thr-1")).value?.items.orEmpty().map { it.body }
        assertTrue("The missed messages must show: $texts", texts.containsAll(listOf("Missed 300", "Missed 11")))
    }

    @Test
    fun ts13_thePastChangesNothingAboutNow() = runTest(UnconfinedTestDispatcher()) {
        val client = liveClient(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler))
        val thread = HostScopedThreadId.format(HUB, "thr-1")
        client.observeThread(thread)
        val question = PendingApproval("req-now", ProviderRequestKind.COMMAND, detail = "ls")
        fun said(id: String, kind: ThreadMessageKind, seq: Long?, run: String, live: Boolean = false) =
            ThreadFeedItem(id, kind, "", id, "now", runId = run, seq = seq, isStreaming = live, createdAtEpochMs = seq)
        val flow = client.runtime.threadFlows.getValue(thread)
        flow.value = snapshot(streaming = true, approvals = listOf(question), more = true).copy(
            threadId = thread,
            items = listOf(said("stream-now", ThreadMessageKind.ASSISTANT, null, "r9", live = true), said("now", ThreadMessageKind.USER, 900, "r9"), said("before", ThreadMessageKind.USER, 5, "r1")),
            runBoundaries = listOf(ThreadRunBoundary("r1", 1_000, 2_000), ThreadRunBoundary("r9", 9_000_000_000_000)),
        )
        val delta = client.runtime.streamingDeltaFlows.getOrPut(thread) { MutableStateFlow("") }.apply { value = "Half a sen" }
        // The answer to req-old is on the newer part, which comes first.
        ThreadLogFactsStore.record("thr-1", listOf(JSONObject("""{"seq":500,"type":"request.resolved","requestId":"req-old","outcome":"accept"}""")))
        client.runtime.frames.handleInboundFrame(HUB, client.runtime.attachedSockets.getValue(HUB).socketId, """{"type":"history_backfill","reqId":"x","threadId":"thr-1","hasMore":false,"lines":[
            {"seq":300,"type":"checkpoint","at":"2026-12-20T09:00:00Z","fold":{"queuedInputs":[],"pendingRequests":[]}},
            {"seq":301,"type":"input.accepted","inputId":"missed","mode":"followup","from":{"kind":"user"},"text":"Missed"},
            {"seq":302,"type":"run.started","runId":"r5","inputIds":["missed"],"at":"2026-12-20T09:00:01Z"},
            {"seq":303,"type":"request.opened","requestId":"req-old","kind":"approval","runId":"r5","summary":"Run it?"},
            {"seq":304,"type":"item.completed","runId":"r5","item":{"id":"a5","type":"assistant_message","status":"completed","text":"Old answer"}},
            {"seq":305,"type":"run.finished","runId":"r5","at":"2026-12-20T09:00:09Z"},
            {"seq":306,"type":"run.started","runId":"r6","inputIds":[],"at":"2026-12-20T09:01:00Z"}]}""")
        val after = requireNotNull(flow.value)
        assertTrue("The turn still runs", after.isStreaming)
        assertEquals("r9", after.runBoundaries.last().runId)
        assertEquals(listOf("r9"), after.runBoundaries.filter { it.finishedAtEpochMs == null }.map { it.runId })
        assertEquals("Half a sen", delta.value)
        assertEquals(listOf("req-now"), after.openApprovals().map { it.requestId })
        assertTrue("Earlier pages stay reachable", after.hasMoreHistory)
        val order = after.items.map { it.id }.filter { it in setOf("stream-now", "now", "a5", "missed", "before") }
        assertEquals("Newest first, the missed part in between", listOf("stream-now", "now", "a5", "missed", "before"), order)
    }

    @Test
    fun ts13_aFailedPartIsAskedForAgainAndThenLeftToLoadEarlier() = runTest(UnconfinedTestDispatcher()) {
        assertNull(ThreadReplayGap.of(JSONObject("{}")))
        assertEquals(ThreadReplayGap(11, 500), ThreadReplayGap.of(JSONObject("""{"replayGap":{"fromSeq":11,"toSeq":500}}""")))
        val answers = ArrayDeque(listOf(true, false, true))
        assertTrue(ThreadReplayGapFiller.fillOwned(key, isOpen = { answers.isNotEmpty() }) { answers.removeFirst() })
        assertFalse(ThreadReplayGapFiller.fillOwned(key, isOpen = { true }) { false })
    }

    @Test
    fun ts13_missedLinesFinishWhatWasOnScreenWhenThePhoneLeft() = runTest(UnconfinedTestDispatcher()) {
        val client = liveClient(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler))
        val thread = HostScopedThreadId.format(HUB, "thr-1")
        client.observeThread(thread)
        fun frame(json: String) = client.runtime.frames.handleInboundFrame(HUB, client.runtime.attachedSockets.getValue(HUB).socketId, json)
        fun lines(vararg lines: String) = frame("""{"type":"thread_event_batch","threadId":"thr-1","lines":[${lines.joinToString()}]}""")
        lines(
            """{"seq":1,"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-20T09:00:00Z"}""",
            """{"seq":2,"type":"item.completed","runId":"r1","item":{"id":"ap-1","type":"approval_request","requestId":"codex:1","requestKind":"command","prompt":"Run it?"}}""",
            """{"seq":2,"type":"request.opened","runId":"r1","requestId":"req-1","itemId":"ap-1","kind":"approval","summary":"Run it?"}""",
            """{"seq":3,"type":"input.accepted","inputId":"gone","mode":"followup","from":{"kind":"user"},"text":"Never mind"}""",
            """{"seq":4,"type":"input.accepted","inputId":"nudge","mode":"steer","from":{"kind":"user"},"text":"Use Kotlin"}""",
        )
        frame("""{"type":"item_started","threadId":"thr-1","runId":"r1","item":{"id":"c1","type":"command_execution","command":"ls"}}""")
        fun now() = requireNotNull(client.runtime.threadFlows.getValue(thread).value)
        assertEquals(ToolCallStatus.RUNNING, now().items.first { it.id == "c1" }.toolCall?.status)
        assertEquals(listOf("req-1"), now().openApprovals().map { it.requestId })
        assertTrue(now().items.any { it.id == "gone" })

        // Back after a long time: a newer turn runs, and the part in between arrives newest first.
        lines("""{"seq":900,"type":"run.started","runId":"r9","inputIds":[],"at":"2026-12-20T12:00:00Z"}""")
        fun part(vararg lines: String) = frame("""{"type":"history_backfill","reqId":"x","threadId":"thr-1","hasMore":false,"lines":[${lines.joinToString()}]}""")
        part("""{"seq":401,"type":"input.cancelled","inputId":"late"}""")
        part(
            """{"seq":300,"type":"item.completed","runId":"r1","item":{"id":"c1","type":"command_execution","status":"completed","command":"ls","exitCode":0}}""",
            """{"seq":301,"type":"request.resolved","requestId":"req-1","outcome":"accept"}""",
            """{"seq":302,"type":"input.cancelled","inputId":"gone"}""",
            """{"seq":303,"type":"input.steer_read","inputId":"nudge","at":"2026-12-20T09:00:05Z"}""",
            """{"seq":304,"type":"input.accepted","inputId":"late","mode":"followup","from":{"kind":"user"},"text":"Too late"}""",
            """{"seq":305,"type":"run.finished","runId":"r1","at":"2026-12-20T09:01:00Z"}""",
        )
        assertEquals("The command finished", ToolCallStatus.SUCCEEDED, now().items.single { it.id == "c1" }.toolCall?.status)
        assertEquals("The answer given elsewhere closes the approval", emptyList<String>(), now().openApprovals().map { it.requestId })
        assertEquals("A cancelled message was never sent", emptyList<String>(), now().items.map { it.id }.filter { it == "gone" || it == "late" })
        assertNotNull("The steer was read", now().items.first { it.id == "nudge" }.readAtEpochMs)
        assertTrue(now().isStreaming)
        assertEquals(listOf("r9"), now().runBoundaries.filter { it.finishedAtEpochMs == null }.map { it.runId })
    }

    @Test
    fun steerOrder_steerNowOnASecondQueuedMessageLeavesThePreviousAnswerInPlace() {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"$rawThread","hasMore":false,"lines":[
            {"seq":1,"type":"input.accepted","inputId":"first","text":"First","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:00Z"},
            {"seq":2,"type":"run.started","runId":"r0","inputIds":["first"],"at":"2026-12-20T09:00:00Z"},
            {"seq":3,"type":"input.accepted","inputId":"b1","text":"B1","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:01Z"},
            {"seq":4,"type":"input.accepted","inputId":"b2","text":"B2","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:02Z"},
            {"seq":5,"type":"item.completed","runId":"r0","item":{"id":"answer","type":"assistant_message","status":"completed","text":"Done"}},
            {"seq":6,"type":"run.finished","runId":"r0","at":"2026-12-20T09:01:00Z"},
            {"seq":7,"type":"run.started","runId":"r1","inputIds":["b1"],"at":"2026-12-20T09:01:01Z"},
            {"seq":8,"type":"item.completed","runId":"r1","item":{"id":"work","type":"command_execution","status":"completed","command":"ls"}},
            {"seq":9,"type":"input.steering","inputId":"b2","runId":"r1","at":"2026-12-20T09:01:10Z"}]}""")
        val shown = ThreadLogFactsStore.arrangeSteers(rawThread, page.items, "r1")
        assertEquals(listOf("first", "b1", "answer", "work", "b2"), shown.asReversed().map { it.id })
        val latest = ThreadFeedSourceResolver.resolve(null, shown, isStreaming = true, boundaries = page.runBoundaries).latestRun
        assertEquals("The turn that runs is still the latest one", "r1", latest?.runId)
        assertTrue(latest?.isUnsettled == true)
    }

    @Test
    fun steerOrder_steerNowKeepsALaterQueuedMessageBelow() {
        fun shown(vararg later: String): List<String> {
            ThreadLogFactsStore.clearAllForTests()
            val lines = listOf(
                """{"seq":1,"type":"input.accepted","inputId":"first","text":"First","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:00Z"}""",
                """{"seq":2,"type":"run.started","runId":"r1","inputIds":["first"],"at":"2026-12-20T09:00:00Z"}""",
                """{"seq":3,"type":"input.accepted","inputId":"b","text":"B","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:20Z"}""",
                """{"seq":4,"type":"input.accepted","inputId":"q","text":"Q","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:30Z"}""",
                """{"seq":5,"type":"item.completed","runId":"r1","item":{"id":"command","type":"command_execution","status":"completed","command":"ls","startedAt":"2026-12-20T09:00:10Z"}}""",
                """{"seq":6,"type":"input.steering","inputId":"b","runId":"r1","at":"2026-12-20T09:00:40Z"}""",
            ) + later
            val page = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"$rawThread","hasMore":false,"lines":[${lines.joinToString()}]}""")
            return ThreadLogFactsStore.arrangeSteers(rawThread, page.items, "r1").asReversed().map { it.id }
        }
        assertEquals(listOf("first", "command", "b", "q"), shown())
        assertEquals(
            "It stays there once it has a turn of its own", listOf("first", "command", "b", "q"),
            shown(
                """{"seq":7,"type":"run.finished","runId":"r1","at":"2026-12-20T09:01:00Z"}""",
                """{"seq":8,"type":"run.started","runId":"r2","inputIds":["q"],"at":"2026-12-20T09:01:01Z"}""",
            ),
        )
    }

    @Test
    fun steerOrder_aDeclinedSteerSentAgainSitsWhereItWasSentAgain() {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"$rawThread","hasMore":false,"lines":[
            {"seq":1,"type":"input.accepted","inputId":"first","text":"First","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:00Z"},
            {"seq":2,"type":"run.started","runId":"r0","inputIds":["first"],"at":"2026-12-20T09:00:00Z"},
            {"seq":3,"type":"input.accepted","inputId":"b","text":"B","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:10Z"},
            {"seq":4,"type":"input.accepted","inputId":"s","text":"S","mode":"steer","from":{"kind":"user"},"at":"2026-12-20T09:00:20Z"},
            {"seq":5,"type":"input.delivered","inputId":"s","runId":"r0","as":"steer","outcome":"declined","at":"2026-12-20T09:00:21Z"},
            {"seq":6,"type":"item.completed","runId":"r0","item":{"id":"answer","type":"assistant_message","status":"completed","text":"Done","startedAt":"2026-12-20T09:00:30Z"}},
            {"seq":7,"type":"run.finished","runId":"r0","at":"2026-12-20T09:01:00Z"},
            {"seq":8,"type":"run.started","runId":"r1","inputIds":["b"],"at":"2026-12-20T09:01:01Z"},
            {"seq":9,"type":"item.completed","runId":"r1","item":{"id":"work","type":"command_execution","status":"completed","command":"ls","startedAt":"2026-12-20T09:01:05Z"}},
            {"seq":10,"type":"input.steering","inputId":"s","runId":"r1","at":"2026-12-20T09:01:10Z"}]}""")
        val shown = ThreadLogFactsStore.arrangeSteers(rawThread, page.items, "r1").asReversed().map { it.id }
        assertEquals(listOf("first", "b", "answer", "work", "s"), shown)
    }

    @Test
    fun steerOrder_aFollowUpQueuedAfterASteerStaysBelowIt() {
        fun shown(vararg later: String): List<String> {
            ThreadLogFactsStore.clearAllForTests()
            val lines = listOf(
                """{"seq":1,"type":"input.accepted","inputId":"first","text":"First","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:00Z"}""",
                """{"seq":2,"type":"run.started","runId":"r1","inputIds":["first"],"at":"2026-12-20T09:00:00Z"}""",
                """{"seq":3,"type":"input.accepted","inputId":"steer","text":"Steer","mode":"steer","from":{"kind":"user"},"at":"2026-12-20T09:00:20Z"}""",
                """{"seq":4,"type":"input.accepted","inputId":"next","text":"Next","mode":"followup","from":{"kind":"user"},"at":"2026-12-20T09:00:30Z"}""",
                """{"seq":5,"type":"item.completed","runId":"r1","item":{"id":"command","type":"command_execution","status":"completed","command":"ls","startedAt":"2026-12-20T09:00:10Z"}}""",
            ) + later
            val page = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"$rawThread","hasMore":false,"lines":[${lines.joinToString()}]}""")
            return ThreadLogFactsStore.arrangeSteers(rawThread, page.items, "r1").asReversed().map { it.id }
        }
        assertEquals(listOf("first", "command", "steer", "next"), shown())
        assertEquals(
            "It stays there once it has a turn of its own", listOf("first", "command", "steer", "next"),
            shown(
                """{"seq":6,"type":"run.finished","runId":"r1","at":"2026-12-20T09:01:00Z"}""",
                """{"seq":7,"type":"run.started","runId":"r2","inputIds":["next"],"at":"2026-12-20T09:01:01Z"}""",
            ),
        )
    }

    @Test
    fun steerOrder_aSteerStaysWhereItWasSent() = runTest(UnconfinedTestDispatcher()) {
        val client = liveClient(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler))
        val thread = HostScopedThreadId.format(HUB, rawThread)
        client.observeThread(thread)
        fun frame(json: String) = client.runtime.frames.handleInboundFrame(HUB, client.runtime.attachedSockets.getValue(HUB).socketId, json)
        fun lines(vararg lines: String) = frame("""{"type":"thread_event_batch","threadId":"$rawThread","lines":[${lines.joinToString()}]}""")
        fun item(id: String, status: String, startedAt: String?) =
            """{"id":"$id","type":"command_execution","status":"$status","command":"$id"${if (startedAt == null) "" else ",\"startedAt\":\"$startedAt\""}}"""
        fun started(id: String, startedAt: String? = null) =
            frame("""{"type":"item_started","threadId":"$rawThread","runId":"r1","item":${item(id, "running", startedAt)}}""")
        fun done(seq: Int, id: String, startedAt: String? = null) =
            lines("""{"seq":$seq,"type":"item.completed","runId":"r1","item":${item(id, "completed", startedAt)}}""")
        fun user(seq: Int, id: String, mode: String, at: String) =
            lines("""{"seq":$seq,"type":"input.accepted","inputId":"$id","mode":"$mode","from":{"kind":"user"},"text":"$id","at":"$at"}""")
        user(1, "ask", "followup", "2026-12-20T09:00:00Z")
        lines("""{"seq":2,"type":"run.started","runId":"r1","inputIds":["ask"],"at":"2026-12-20T09:00:00Z"}""")
        user(3, "queued", "followup", "2026-12-20T09:00:01Z")
        done(4, "c1")
        started("c2", "2026-12-20T09:00:10Z")
        started("c3")
        user(5, "steer", "steer", "2026-12-20T09:00:20Z")
        started("c4", "2026-12-20T09:00:30Z")
        done(6, "c4", "2026-12-20T09:00:30Z")
        done(7, "c2", "2026-12-20T09:00:10Z")
        done(8, "c3")
        lines("""{"seq":9,"type":"input.steering","inputId":"queued","runId":"r1","at":"2026-12-20T09:00:40Z"}""")
        done(10, "c5", "2026-12-20T09:00:50Z")

        val feed = requireNotNull(client.runtime.threadFlows.getValue(thread).value)
        val controller = ThreadFeedController(key, HostClient(thread = feed), backgroundScope)
        val shown = controller.uiState.first { it.rows.isNotEmpty() }.rows.flatMap { row ->
            when (row) {
                is ThreadFeedRow.Message -> listOf(row.message.item.id)
                is ThreadFeedRow.WorkRow -> listOf(row.activity.id.removeSuffix(":tool"))
                is ThreadFeedRow.WorkGroup -> row.activities.map { it.id.removeSuffix(":tool") }
                else -> emptyList()
            }
        }
        assertEquals("Each steer below what was on screen when it was sent", listOf("ask", "c1", "c2", "c3", "steer", "c4", "queued", "c5"), shown)
    }

    @Test
    fun aLinkShowsFilesTerminalAndGitOnceTheThreadIsKnown() {
        val client = HostClient(thread = snapshot())
        val known = client.workspace.value.threads
        client.know(emptyList())
        val destinations = ThreadChromeDestinations(openFiles = {}, openTerminal = {}, openGitOverview = {})
        mounted(client, destinations = destinations) {
            assertNull("Nothing says yet where the thread works", findContaining("erminal"))
            client.know(known)
            idle()
            assertNotNull(findContaining("erminal"))
            click("Thread actions")
            assertNotNull(find("Open files"))
            assertNotNull(find("Open git controls"))
        }
        // A link to a thread on another machine names that machine inside the thread id.
        assertEquals(GoatThreadRef("node-b", "thr-7"), GoatThreadRef(HUB, "goat2-remote:node-b:thr-7").withBareThreadId())
        assertEquals(GoatThreadRef(HUB, "thr-7"), GoatThreadRef(HUB, "thr-7").withBareThreadId())
    }
}
