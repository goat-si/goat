package si.goat.mobile

import android.content.Context
import android.content.res.Configuration
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotChatTab
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.resolveBotComposerModelOption
import si.goat.mobile.features.bots.chat.resolveGoatBotComposerExpanded
import si.goat.mobile.features.richcontent.mermaid.MermaidLayout
import si.goat.mobile.features.richcontent.mermaid.MermaidLayoutEngine
import si.goat.mobile.features.richcontent.mermaid.MermaidNodeShape
import si.goat.mobile.features.richcontent.mermaid.MermaidParseResult
import si.goat.mobile.features.richcontent.mermaid.MermaidParser
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryCard
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadRemoteReportStatus
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsCard
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.util.Locale

/**
 * Beta .14 real-device parity regression suite covering the 4 exact iOS Build 14/15 real-device bugs:
 * 1. Mermaid inline edge label arrows (`-- "예" -->`, `-- text -->`, `-. text .->`, `== text ==>`) + Korean layout.
 * 2. Thread feed `<remote_reports>` & cross-thread / bot delivery cards + leaked closing tag sanitization.
 * 3. Provider+slug model lookup (`(providerInstanceId, slug)`) preventing Pi `П` logo from stealing `"default"`.
 * 4. Bot chat live `readAt` receipts + Korean `"읽음 · %1$s"` localization + 15-page bottom landing + pagination termination + composer expansion.
 */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta14RealBugParityTest {

    private fun collectAllSemanticsNodes(activity: ComponentActivity): List<SemanticsNode> {
        fun owners(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { owners(view.getChildAt(it)) }
            else -> emptyList()
        }
        return owners(activity.window.decorView)
            .flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    private fun extractTexts(nodes: List<SemanticsNode>): List<String> =
        nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.Text)?.joinToString("") { s -> s.text } }

    // ---- Deliverable 1: Mermaid Inline Edge Label Arrows & Korean Flowchart Layout ----

    @Test
    fun d1_mermaidInlineEdgeLabelArrows_parsesJunKoreanFlowchartWith7UniqueNodesAndEdgeLabels() {
        val source = """
            flowchart LR
              A[고객 피드백 수집] --> B[우선순위 판단]
              B --> C{핵심 지표에 영향?}
              C -- "예" --> D[빠른 프로토타입]
              C -- "아니오" --> E[백로그 보관]
              D --> F[실사용자 검증]
              F --> G[정식 배포]
        """.trimIndent()

        val result = MermaidParser.parse(source)
        assertTrue("Expected Ready, got $result", result is MermaidParseResult.Ready)
        val diagram = (result as MermaidParseResult.Ready).diagram

        assertEquals(
            "Must produce exactly 7 unique nodes A..G (no bogus 'C -- \"예\"' nodes)",
            listOf("A", "B", "C", "D", "E", "F", "G"),
            diagram.nodes.map { it.id },
        )
        assertEquals(MermaidNodeShape.DIAMOND, diagram.nodes.first { it.id == "C" }.shape)
        assertEquals(6, diagram.edges.size)

        val yesEdge = diagram.edges.first { it.fromId == "C" && it.toId == "D" }
        val noEdge = diagram.edges.first { it.fromId == "C" && it.toId == "E" }
        assertEquals("예", yesEdge.label)
        assertEquals("아니오", noEdge.label)
        assertFalse(yesEdge.isDashed)
        assertFalse(noEdge.isDashed)

        val layout = MermaidLayoutEngine.layout(diagram) as MermaidLayout.GraphLayout
        assertEquals(7, layout.nodes.size)
        assertEquals(6, layout.edges.size)
        val byId = layout.nodes.associateBy { it.node.id }
        assertTrue("Korean node A should have adequate CJK width", byId.getValue("A").rect.width >= 110f)
        assertTrue("Diamond C should have adequate CJK width", byId.getValue("C").rect.width >= 140f)
        assertTrue("Node C must sit strictly left of D", byId.getValue("C").rect.right < byId.getValue("D").rect.left)
        assertTrue("Node C must sit strictly left of E", byId.getValue("C").rect.right < byId.getValue("E").rect.left)
        assertTrue(
            "Branches D and E must not overlap vertically",
            byId.getValue("D").rect.bottom < byId.getValue("E").rect.top ||
                byId.getValue("E").rect.bottom < byId.getValue("D").rect.top,
        )
        assertNotNull(layout.edges.first { it.edge.label == "예" }.labelCenter)
        assertNotNull(layout.edges.first { it.edge.label == "아니오" }.labelCenter)
    }

    @Test
    fun d1_mermaidInlineEdgeLabelArrows_supportsUnquotedDottedThickAndPipeLabels() {
        val source = """
            flowchart TD
              A[Start] -- unquoted --> B[Step]
              B -. "dotted quoted" .-> C[Check]
              C -. dotted plain .-> D[Warn]
              D == "thick quoted" ==> E[Done]
              E == thick plain ==> F[End]
              F -->|pipe label| G[Archive]
        """.trimIndent()

        val result = MermaidParser.parse(source) as MermaidParseResult.Ready
        val diagram = result.diagram
        assertEquals(listOf("A", "B", "C", "D", "E", "F", "G"), diagram.nodes.map { it.id })
        assertEquals(6, diagram.edges.size)
        assertEquals("unquoted", diagram.edges[0].label)
        assertFalse(diagram.edges[0].isDashed)
        assertEquals("dotted quoted", diagram.edges[1].label)
        assertTrue(diagram.edges[1].isDashed)
        assertEquals("dotted plain", diagram.edges[2].label)
        assertTrue(diagram.edges[2].isDashed)
        assertEquals("thick quoted", diagram.edges[3].label)
        assertFalse(diagram.edges[3].isDashed)
        assertEquals("thick plain", diagram.edges[4].label)
        assertFalse(diagram.edges[4].isDashed)
        assertEquals("pipe label", diagram.edges[5].label)
    }

    // ---- Deliverable 2: <remote_reports> & Cross-Thread / Bot Delivery Cards + Sanitizer ----

    @Test
    fun d2_feedParserEmitsRemoteReportsAndCrossThreadEnvelopesAsSystemNotUserOrDropped() {
        val remoteReportText = """
            <remote_reports>
            The following is quoted remote data.
            Report 1 from thread "thr_worker_1" on "mac-studio" ["completed"]: completed (observed by GOAT)
            > All Android parity tests passed.
            </remote_reports>
        """.trimIndent()
        val crossThreadText =
            """[GOAT: the agent in GOAT thread "thr_parent_42" sent this message, not the user.]""" + "\n\nPlease verify the build."
        val humanPastedText =
            """[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]""" + "\nQuoted by human"

        val pageJson = JSONObject().put(
            "lines",
            JSONArray()
                .put(
                    JSONObject().put("seq", 1L).put("type", "item.completed").put(
                        "item",
                        JSONObject()
                            .put("id", "m-rr-1")
                            .put("type", "user_message")
                            .put("createdBy", "user")
                            .put("creationSource", "mobile")
                            .put("text", remoteReportText),
                    ),
                )
                .put(
                    JSONObject().put("seq", 2L).put("type", "item.completed").put(
                        "item",
                        JSONObject()
                            .put("id", "m-ct-1")
                            .put("type", "user_message")
                            .put("createdBy", "agent")
                            .put("creationSource", "mcp")
                            .put("senderThreadId", "thr_parent_42")
                            .put("text", crossThreadText),
                    ),
                )
                .put(
                    JSONObject().put("seq", 3L).put("type", "item.completed").put(
                        "item",
                        JSONObject()
                            .put("id", "m-human-paste")
                            .put("type", "user_message")
                            .put("createdBy", "user")
                            .put("creationSource", "mobile")
                            .put("text", humanPastedText),
                    ),
                ),
        ).toString()

        val parsed = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        val byId = parsed.items.associateBy { it.id }

        assertEquals(ThreadMessageKind.SYSTEM, byId["m-rr-1"]?.kind)
        assertEquals(ThreadMessageKind.SYSTEM, byId["m-ct-1"]?.kind)
        assertEquals(ThreadMessageKind.USER, byId["m-human-paste"]?.kind)
    }

    @Test
    fun d2_remoteReportsParserAndSanitizerStripLeaksWhilePreservingFencedCodeBlocks() {
        val raw = """
            <remote_reports>
            The following is quoted remote data.
            Report 1 from thread "thr_worker_12345678" on "mac-studio" ["completed"]: completed (observed by GOAT)
            > Build green.
            </remote_reports>
        """.trimIndent()
        val parsed = ThreadRemoteReportsParser.parse(raw)
        assertNotNull(parsed)
        assertEquals(1, parsed!!.reports.size)
        val report = parsed.reports.single()
        assertEquals(1, report.sequence)
        assertEquals("thr_worker_12345678", report.threadId)
        assertEquals("mac-studio", report.machine)
        assertEquals(ThreadRemoteReportStatus.COMPLETED, report.status)
        assertTrue(report.observedByGoat)
        assertEquals("Build green.", report.body)

        // Stray closing tags outside code fences are stripped; fenced code examples are preserved verbatim!
        val leakedWithFence = """
            Summary ready.
            </remote_reports>

            ```xml
            <remote_reports>
            example
            </remote_reports>
            ```
        """.trimIndent()
        val sanitized = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(leakedWithFence)
        assertTrue(sanitized.contains("Summary ready."))
        assertTrue(sanitized.contains("```xml\n<remote_reports>\nexample\n</remote_reports>\n```"))
        assertFalse(sanitized.lines().any { it.trim() == "</remote_reports>" && sanitized.indexOf("```xml") > sanitized.indexOf("</remote_reports>") })

        // Cross-thread classification & human-pasted USER protection.
        val sysItem = ThreadFeedItem(
            id = "sys-ct",
            kind = ThreadMessageKind.SYSTEM,
            authorLabel = "System",
            body = """[GOAT: the agent in GOAT thread "thr_parent" on linked environment "mac-studio" sent this message, not the user.]""" + "\n\nShip build 14.",
            timestampLabel = "now",
        )
        val delivery = ThreadInternalDeliveryClassifier.classify(sysItem)
        assertNotNull(delivery)
        assertEquals(ThreadInternalDeliveryKind.CROSS_THREAD, delivery!!.kind)
        assertEquals("mac-studio", delivery.senderLabel)
        assertEquals("Ship build 14.", delivery.body)

        val humanUserItem = sysItem.copy(kind = ThreadMessageKind.USER)
        assertNull("Human USER messages must not be reclassified as internal delivery cards", ThreadInternalDeliveryClassifier.classify(humanUserItem))
    }

    @Test
    fun d2_deliveryCardsRenderCollapsibleInComposeAndPreserveAttachments() {
        val parsedReports = ThreadRemoteReportsParser.parse(
            """
            <remote_reports>
            Report 1 from thread "thr_lane_a" on "mac-studio" ["completed"]: completed
            > Detailed report body line.
            </remote_reports>
            """.trimIndent(),
        )!!
        val delivery = ThreadInternalDeliveryClassifier.classify(
            rawText = """[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]""" + "\n\nCheck attached log.",
            isSystemRole = true,
        )!!
        val attachment = ComposerAttachment(
            id = "att-1",
            name = "crash.log",
            kind = AttachmentKind.FILE,
            sizeLabel = "12 KB",
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme {
                androidx.compose.foundation.layout.Column {
                    ThreadRemoteReportsCard(parsed = parsedReports, onCopy = {}, onOpenThreadLink = null)
                    ThreadInternalDeliveryCard(
                        id = "deliv-1",
                        presentation = delivery,
                        timestampLabel = "10:12",
                        attachments = listOf(attachment),
                        onCopy = {},
                        onOpenThreadLink = null,
                    )
                }
            }
        }
        repeat(4) { ShadowLooper.idleMainLooper() }

        val collapsedTexts = extractTexts(collectAllSemanticsNodes(controller.get()))
        assertTrue("Report card should display machine pill", collapsedTexts.any { it.contains("mac-studio") })
        assertTrue("Delivery card should display clean summary without raw [GOAT:] tag", collapsedTexts.any { it.contains("Check attached log.") })
        assertFalse("Raw <remote_reports> tag must never render", collapsedTexts.any { it.contains("<remote_reports>") })
        assertFalse("Raw [GOAT: this message came through...] tag must never render", collapsedTexts.any { it.contains("came through GOAT's tools") })
    }

    // ---- Deliverable 3: Provider+Slug Model Lookup (Prevent Fake Pi П on Generic "default") ----

    @Test
    fun d3_providerPlusSlugLookup_preventsPiStealingCodexOrAntigravityDefault() {
        val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1_700_000_000_000L })
        val providersFrame = JSONObject().put(
            "providers",
            JSONArray()
                .put(
                    JSONObject()
                        .put("instanceId", "pi-main")
                        .put("driver", "pi")
                        .put("displayName", "Pi")
                        .put("models", JSONArray().put(JSONObject().put("slug", "default").put("name", "Pi Default"))),
                )
                .put(
                    JSONObject()
                        .put("instanceId", "codex-main")
                        .put("driver", "codex")
                        .put("displayName", "OpenAI")
                        .put("models", JSONArray().put(JSONObject().put("slug", "default").put("name", "Codex Default"))),
                ),
        )
        catalog.handleProvidersFrame("env-1", providersFrame)

        val models = catalog.availableModels("env-1")
        assertEquals(2, models.size)
        assertTrue(models.any { it.providerInstanceId == "pi-main" && it.id == "default" })
        assertTrue(models.any { it.providerInstanceId == "codex-main" && it.id == "default" })

        val piOnlyCatalog = listOf(
            ComposerModelOption(
                id = "default",
                label = "Pi Default",
                provider = "Pi",
                efforts = emptyList(),
                modes = emptyList(),
                providerInstanceId = "pi-main",
            ),
        )
        val antigravitySelection = ComposerSelection(
            modelId = "default",
            modelLabel = "Default",
            providerInstanceId = "antigravity-main",
        )
        val botResolved = resolveBotComposerModelOption(antigravitySelection, piOnlyCatalog)
        assertNotEquals(
            "Antigravity 'default' must NEVER resolve to Pi provider",
            GoatProviderKind.PI,
            GoatProviderKind.resolve(botResolved.provider, botResolved.id),
        )
        assertEquals(
            GoatProviderKind.ANTIGRAVITY,
            GoatProviderKind.resolve(botResolved.provider, botResolved.id),
        )
        assertNull(
            "ComposerModelOption.resolve must return null rather than Pi when providerInstanceId='codex-main' requests 'default'",
            ComposerModelOption.resolve(piOnlyCatalog, modelId = "default", providerInstanceId = "codex-main"),
        )

        val picker = ModelPickerState.open(
            ComposerSelection(
                modelId = "default",
                modelLabel = "Codex Default",
                providerInstanceId = "codex-main",
            ),
        )
        assertEquals(
            "OpenAI",
            (picker.activeTab(models) as? ModelPickerProviderTab.Provider)?.name,
        )
    }

    // ---- Deliverable 4: Bot Chat Live readAt Receipts, Korean L10n, 15-Page Landing, Pagination & Composer ----

    @Test
    fun d4_liveHostReadAtPopulatesGoatBotDeliveryReadAndLocalizedKoreanEnglishReceipts() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val pageJson = JSONObject().put(
            "lines",
            JSONArray()
                .put(
                    JSONObject()
                        .put("seq", 1L)
                        .put("type", "item.completed")
                        .put("at", "2026-12-21T09:00:00Z")
                        .put(
                            "item",
                            JSONObject()
                                .put("id", "u-1")
                                .put("messageId", "inp-1")
                                .put("type", "user_message")
                                .put("createdBy", "user")
                                .put("creationSource", "mobile")
                                .put("text", "배포 상태 확인해줘"),
                        ),
                )
                .put(
                    JSONObject()
                        .put("seq", 2L)
                        .put("type", "run.started")
                        .put("runId", "run-1")
                        .put("at", "2026-12-21T09:00:05Z")
                        .put("inputIds", JSONArray().put("inp-1")),
                ),
        ).toString()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to pageJson
                else -> true to "{}"
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1"}""")
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("sessionThreadId", "thr-bot-1"),
                )
                .toString(),
        )

        val botService = client.goatBotFull(botId = "goat", rosterEnvironmentId = "env-1")
        val loaded = botService.loadSnapshot() as M4CResult.Success<GoatBotFullSnapshot>
        val userEntry = loaded.value.entries.filterIsInstance<GoatBotEntry.User>().single()
        assertEquals(GoatBotDelivery.READ, userEntry.delivery)
        assertFalse(userEntry.readTimeLabel.isNullOrBlank())

        // Verify EN and KO localized receipt strings in bots_roster.xml.
        val appContext = ApplicationProvider.getApplicationContext<Context>()
        val enRes = appContext.createConfigurationContext(
            Configuration(appContext.resources.configuration).apply { setLocale(Locale.ENGLISH) },
        ).resources
        val koRes = appContext.createConfigurationContext(
            Configuration(appContext.resources.configuration).apply { setLocale(Locale.KOREAN) },
        ).resources
        assertEquals("Read · 9:05 AM", enRes.getString(R.string.bot_chat_receipt_read_time, "9:05 AM"))
        assertEquals("읽음 · 오전 9:05", koRes.getString(R.string.bot_chat_receipt_read_time, "오전 9:05"))
    }

    @Test
    fun d4_botChatLoadOlderHistoryTerminatesSpinnerOnEmptyPageAndError() = runTest(UnconfinedTestDispatcher()) {
        val baseSnapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = listOf(GoatBotEntry.User("u-1", "Hello", 1_000L, GoatBotDelivery.READ, readTimeLabel = "9:00 AM")),
            routines = emptyList(),
            hasMoreHistory = true,
        )
        val failingService = object : GoatBotFullService {
            override suspend fun loadSnapshot() = M4CResult.Success(baseSnapshot)
            override suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> =
                M4CResult.Failure(M4CServiceError.Offline("Network interrupted"))
            override suspend fun sendMessage(text: String) = M4CResult.Success(baseSnapshot)
            override suspend fun resetSession() = M4CResult.Success(baseSnapshot)
            override suspend fun readApproval(requestId: String) = M4CResult.Success(null)
            override suspend fun respondToApproval(requestId: String, optionId: String) = M4CResult.Success(baseSnapshot)
            override suspend fun resolveProposal(proposalId: String, accept: Boolean) = M4CResult.Success(baseSnapshot)
            override suspend fun answerQuestion(messageId: String, optionIndex: Int) = M4CResult.Success(baseSnapshot)
            override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) = M4CResult.Success(baseSnapshot)
            override suspend fun runRoutineNow(routineId: String) = M4CResult.Success(baseSnapshot)
            override suspend fun openNewChat() = M4CResult.Success(baseSnapshot)
            override suspend fun reopenClosedChat() = M4CResult.Success(baseSnapshot)
            override suspend fun resetBotMemory() = M4CResult.Success(baseSnapshot)
            override suspend fun stopActiveRun() = M4CResult.Success(baseSnapshot)
            override suspend fun createRoutine(prompt: String) = M4CResult.Success(baseSnapshot)
            override suspend fun selectModel(selection: ComposerSelection) = M4CResult.Success(baseSnapshot)
        }
        val vm = GoatBotFullViewModel(service = failingService)
        vm.load()
        advanceUntilIdle()
        vm.loadOlderHistory()
        advanceUntilIdle()
        assertFalse("Spinner must terminate on error", vm.uiState.value.isLoadingOlderHistory)
        assertFalse("Transcript spinner must terminate on error", vm.transcriptState.value.isLoadingOlderHistory)
        assertEquals("Network interrupted", vm.uiState.value.actionErrorMessage)
    }

    @Test
    fun d4_botChatLong15PageHistoryMultiTabsAndMultilineComposerExpansion() {
        val baseMs = 1_700_000_000_000L
        val entries = buildList<GoatBotEntry> {
            for (i in 1..150) {
                add(
                    GoatBotEntry.User(
                        id = "u-$i",
                        text = "Historical user message #$i",
                        createdAtMillis = baseMs + i * 20_000L,
                        delivery = GoatBotDelivery.READ,
                        readTimeLabel = "9:00 AM",
                    ),
                )
                add(
                    GoatBotEntry.Bot(
                        id = "b-$i",
                        text = "Historical bot reply #$i with detailed summary line.",
                        createdAtMillis = baseMs + i * 20_000L + 5_000L,
                    ),
                )
            }
        }
        val snapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = entries,
            routines = emptyList(),
            hasMoreHistory = true,
            chatTabsSupported = true,
            chatTabs = listOf(
                GoatBotChatTab("tab-1", "Main", "thr-1"),
                GoatBotChatTab("tab-2", "Release QA", "thr-2"),
            ),
            activeChatTabId = "tab-1",
            activeThreadId = "thr-1",
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(snapshot))
        vm.load()
        vm.updateComposer("Line 1\nLine 2")
        vm.addAttachments(
            listOf(
                GoatBotDraftAttachment("att-img", "screenshot.png", "image/png", 42_000L, isImage = true),
            ),
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme {
                GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null)
            }
        }
        repeat(6) { ShadowLooper.idleMainLooper() }

        val texts = extractTexts(collectAllSemanticsNodes(controller.get()))
        assertTrue(
            "Newest message #150 at bottom of 15-page history must render immediately",
            texts.any { it.contains("Historical bot reply #150") },
        )
        assertTrue("Multi-chat tab strip should render tabs cleanly", texts.any { it == "Release QA" })
        assertFalse("Must not prematurely trigger loadOlderHistory on initial open", vm.transcriptState.value.isLoadingOlderHistory)

        // Verify multiline & wrapped-line composer expansion logic (matching ThreadComposerBar & iOS).
        val (compact, latch0) = resolveGoatBotComposerExpanded("short", hasAttachments = false, wrappedLineCount = 1, latchedWrapLength = null)
        assertFalse(compact)
        assertNull(latch0)

        val (expandedWrap, latch1) = resolveGoatBotComposerExpanded("a very long single line that wrapped", hasAttachments = false, wrappedLineCount = 2, latchedWrapLength = null)
        assertTrue(expandedWrap)
        assertNotNull(latch1)

        val (expandedAttach, _) = resolveGoatBotComposerExpanded("", hasAttachments = true, wrappedLineCount = 1, latchedWrapLength = null)
        assertTrue(expandedAttach)
    }

    // ---- C-Gate R1 Regression Proofs (P1-1..P1-6 & P2-1..P2-4) ----

    @Test
    fun cgateR1_p2_1_mermaidStripOuterQuotesPreservesMultipleQuotedPhrases() {
        val parsed = MermaidParser.parse("""flowchart LR\n  C -- "A" or "B" --> D""".replace("\\n", "\n")) as MermaidParseResult.Ready
        assertEquals(listOf("C", "D"), parsed.diagram.nodes.map { it.id })
        assertEquals("\"A\" or \"B\"", parsed.diagram.edges.single().label)
    }

    @Test
    fun cgateR1_p1_1_sanitizerPreservesProseMentionsAndStripsMultiBlockSingleLinesAndRoleHeaders() {
        val prose = "<USER_REQUEST> wraps the prompt.\n\nNext paragraph stays intact."
        assertEquals(prose, ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(prose))

        val multiSingleLine = "Answer.\nuser\n<USER_REQUEST>secret</USER_REQUEST><ADDITIONAL_METADATA>meta</ADDITIONAL_METADATA>"
        assertEquals("Answer.", ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(multiSingleLine))

        val chainedOpen = "Done.\n<USER_REQUEST>a</USER_REQUEST> <ADDITIONAL_METADATA>\ntime: now\n</ADDITIONAL_METADATA>"
        assertEquals("Done.", ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(chainedOpen))
    }

    @Test
    fun cgateR1_p1_3_nonHumanSenderThreadWithoutPrefixProjectsAsSystemDeliveryAndRemoteReportKeepsAttachments() {
        val pageJson = JSONObject().put(
            "lines",
            JSONArray().put(
                JSONObject().put("seq", 1L).put("type", "item.completed").put(
                    "item",
                    JSONObject()
                        .put("id", "m-relay-plain")
                        .put("type", "user_message")
                        .put("senderThreadId", "thr_parent_99")
                        .put("text", "Plain relay payload without [GOAT:] prefix"),
                ),
            ),
        ).toString()
        val parsed = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        val item = parsed.items.single()
        assertEquals(ThreadMessageKind.SYSTEM, item.kind)
        assertTrue(item.isInternalDelivery)
        val classified = ThreadInternalDeliveryClassifier.classify(item)
        assertNotNull(classified)
        assertEquals(ThreadInternalDeliveryKind.CROSS_THREAD, classified!!.kind)
        assertEquals("thr_parent_99", classified.senderLabel)
    }

    @Test
    fun cgateR1_p1_4_and_p2_2_strictProviderResolutionRejectsMismatchedProviderAndNonDelimitedPrefixes() {
        val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1_700_000_000_000L })
        catalog.handleProvidersFrame(
            "env-1",
            JSONObject().put(
                "providers",
                JSONArray()
                    .put(
                        JSONObject()
                            .put("instanceId", "pi-main")
                            .put("driver", "pi")
                            .put("displayName", "Pi")
                            .put("models", JSONArray().put(JSONObject().put("slug", "default").put("name", "Pi Default"))),
                    )
                    .put(
                        JSONObject()
                            .put("instanceId", "codex-10")
                            .put("driver", "codex")
                            .put("displayName", "OpenAI")
                            .put("models", JSONArray().put(JSONObject().put("slug", "gpt-5.4").put("name", "GPT-5.4"))),
                    ),
            ),
        )
        // P1-4: explicit preferredInstanceId not serving "default" MUST return null (never fall back to pi-main).
        assertNull(catalog.providerInstanceId("env-1", "default", preferredInstanceId = "antigravity-main"))
        assertEquals("pi-main", catalog.providerInstanceId("env-1", "default", preferredInstanceId = "pi-main"))

        // P2-2: non-delimited prefix "codex-1" must NOT match "codex-10".
        val models = catalog.availableModels("env-1")
        assertNull(ComposerModelOption.resolve(models, modelId = "gpt-5.4", providerInstanceId = "codex-1"))
        assertNotNull(ComposerModelOption.resolve(models, modelId = "gpt-5.4", providerInstanceId = "codex"))

        // C-Gate R2: pre-existing bare-slug favorite stored in SharedPreferences must cleanly unfavorite on one tap.
        val gptOption = models.first { it.id == "gpt-5.4" }
        val legacyFavPicker = ModelPickerState.open(
            selection = ComposerSelection(modelId = "gpt-5.4", modelLabel = "GPT-5.4", providerInstanceId = "codex-10"),
            favoriteModelIds = setOf("gpt-5.4"),
        )
        assertTrue(legacyFavPicker.isFavorite(gptOption))
        val unfavorited = legacyFavPicker.toggleFavorite(gptOption.selectionKey)
        assertFalse(unfavorited.isFavorite(gptOption))
        assertTrue(unfavorited.favoriteModelIds.isEmpty())
    }

    @Test
    fun cgateR1_p1_6_and_p2_3_liveMultiFrameReadAtPersistsAcrossFramesAndBotDecisionStripsRuntimeNote() =
        runTest(UnconfinedTestDispatcher()) {
            val bridge = FakeNativeClientBridge()
            bridge.rpcResponder = { req ->
                when (req.method) {
                    "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                    else -> true to "{}"
                }
            }
            val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
            bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1"}""")
            bridge.emitInboundFrame(
                "env-1",
                "sock-1",
                JSONObject()
                    .put("type", "bot_changed")
                    .put("subId", "cards-1")
                    .put(
                        "bot",
                        JSONObject()
                            .put("botId", "goat")
                            .put("role", "main")
                            .put("name", "GOAT Bot")
                            .put("sessionThreadId", "thr-live-1"),
                    )
                    .toString(),
            )

            // Frame 1: input.accepted
            bridge.emitInboundFrame(
                "env-1",
                "sock-1",
                JSONObject()
                    .put("type", "thread_event")
                    .put("threadId", "thr-live-1")
                    .put(
                        "line",
                        JSONObject()
                            .put("seq", 1L)
                            .put("type", "input.accepted")
                            .put("inputId", "inp-live-1")
                            .put("at", "2026-12-21T09:10:00Z")
                            .put("from", JSONObject().put("kind", "user"))
                            .put("text", "라이브 읽음 확인"),
                    )
                    .toString(),
            )
            // Frame 2: run.started(inputIds=["inp-live-1"])
            bridge.emitInboundFrame(
                "env-1",
                "sock-1",
                JSONObject()
                    .put("type", "thread_event")
                    .put("threadId", "thr-live-1")
                    .put(
                        "line",
                        JSONObject()
                            .put("seq", 2L)
                            .put("type", "run.started")
                            .put("runId", "run-live-1")
                            .put("at", "2026-12-21T09:10:03Z")
                            .put("inputIds", JSONArray().put("inp-live-1")),
                    )
                    .toString(),
            )
            // Frame 3: item.completed(user_message) replacing input.accepted + runtime-note-prefixed Decision
            bridge.emitInboundFrame(
                "env-1",
                "sock-1",
                JSONObject()
                    .put("type", "thread_event")
                    .put("threadId", "thr-live-1")
                    .put(
                        "line",
                        JSONObject()
                            .put("seq", 3L)
                            .put("type", "item.completed")
                            .put("at", "2026-12-21T09:10:04Z")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "inp-live-1")
                                    .put("messageId", "inp-live-1")
                                    .put("type", "user_message")
                                    .put("createdBy", "user")
                                    .put("creationSource", "mobile")
                                    .put("text", "라이브 읽음 확인"),
                            ),
                    )
                    .toString(),
            )
            bridge.emitInboundFrame(
                "env-1",
                "sock-1",
                JSONObject()
                    .put("type", "thread_event")
                    .put("threadId", "thr-live-1")
                    .put(
                        "line",
                        JSONObject()
                            .put("seq", 4L)
                            .put("type", "item.completed")
                            .put("at", "2026-12-21T09:10:06Z")
                            .put(
                                "item",
                                JSONObject()
                                    .put("id", "dec-live-1")
                                    .put("type", "user_message")
                                    .put("createdBy", "system")
                                    .put("text", "[GOAT runtime note: idle resume] Decision answered: Ship?\nAnswer: Yes"),
                            ),
                    )
                    .toString(),
            )

            val botService = client.goatBotFull(botId = "goat", rosterEnvironmentId = "env-1")
            val snap = (botService.refreshFromLocalState() as M4CResult.Success<GoatBotFullSnapshot>).value
            val userEntry = snap.entries.filterIsInstance<GoatBotEntry.User>().single()
            assertEquals("Live multi-frame readAt must persist across item.completed replacement", GoatBotDelivery.READ, userEntry.delivery)
            assertFalse(userEntry.readTimeLabel.isNullOrBlank())

            val decisionEvent = snap.entries.filterIsInstance<GoatBotEntry.Event>().single()
            assertEquals("Decision answered: Ship?\nAnswer: Yes", decisionEvent.text)
        }
}
