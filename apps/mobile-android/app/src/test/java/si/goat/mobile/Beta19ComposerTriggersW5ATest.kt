package si.goat.mobile

import android.content.ClipData
import android.net.Uri
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.PromptSuggestionFrameStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.designsystem.components.extractClipboardImageUris
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.features.devtools.FileSearchMatchItem
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestListEntry
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.settings.ComputerUseAppRecord
import si.goat.mobile.features.settings.ComputerUseAppsResult
import si.goat.mobile.features.settings.ComputerUsePermissionsResult
import si.goat.mobile.features.settings.GlobalSkillEntry
import si.goat.mobile.features.settings.GlobalSkillsInventoryResult
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.features.threads.agents.TriggerCandidate
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import si.goat.mobile.features.threads.detail.ComposerContextWireContext
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.ComposerMachineRef
import si.goat.mobile.features.threads.detail.ThreadComposerTriggerCoordinator
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.buildComposerPopoverState
import si.goat.mobile.features.threads.detail.detectActiveComposerTrigger
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.usage.ProviderSlashCommandParser
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class Beta19ComposerTriggersW5ATest {

    @Before
    fun setUp() {
        PromptSuggestionFrameStore.clearForTests()
        ProviderSlashCommandParser.clearForTests()
    }

    @After
    fun tearDown() {
        PromptSuggestionFrameStore.clearForTests()
        ProviderSlashCommandParser.clearForTests()
    }

    // -------------------------------------------------------------------------
    // 1. W5-P0-2: $ Skills Trigger (ComposerTriggerDetector + live RPC + 30s TTL)
    // -------------------------------------------------------------------------

    @Test
    fun dollarTriggerUsesDetectorCurrencyGuardAndCodeSuppression() {
        assertNull(detectActiveComposerTrigger("costs \$100"))
        assertNull(detectActiveComposerTrigger("budget \$5k"))
        assertNull(detectActiveComposerTrigger("price \$9.99"))
        assertNull(detectActiveComposerTrigger("inline `\$cxc"))
        assertNull(detectActiveComposerTrigger("```\n\$cxc"))
        assertNull(detectActiveComposerTrigger("foo\$bar"))

        val bare = detectActiveComposerTrigger("\$")
        assertEquals(SuggestionTrigger.SKILL, bare?.trigger)
        assertEquals("", bare?.query)

        val midText = detectActiveComposerTrigger("use \$cxc later", cursor = 8)
        assertEquals(SuggestionTrigger.SKILL, midText?.trigger)
        assertEquals("cxc", midText?.query)
        assertEquals(4, midText?.startIndex)
        assertEquals(8, midText?.endIndex)
    }

    @Test
    fun dollarSkillsFetchesGlobalAndProviderSkillsWith30sTtlCache() = runTest(UnconfinedTestDispatcher()) {
        val nowMs = AtomicLong(1_000L)
        val rescanCalls = AtomicInteger(0)
        val fixture = createFixture(
            nowMs = { nowMs.get() },
            onRescanSkills = {
                rescanCalls.incrementAndGet()
                M4CResult.Success(
                    GlobalSkillsInventoryResult(
                        skills = listOf(
                            GlobalSkillEntry("cxc-loop", "Scoped PABCD loop", "/skills/cxc-loop", builtIn = false),
                            GlobalSkillEntry("goat-discipline", "Verification floor", "/skills/goat-discipline", builtIn = true),
                        ),
                    ),
                )
            },
        )
        ProviderSlashCommandParser.parseAndStore(
            targetEnv = "env-mac",
            wireTargetEnv = "env-mac",
            providersArr = JSONArray().put(
                JSONObject()
                    .put("instanceId", "codex")
                    .put("driver", "codex")
                    .put(
                        "skills",
                        JSONArray().put(
                            JSONObject()
                                .put("name", "provider-review")
                                .put("description", "Built-in provider review")
                                .put("enabled", true),
                        ),
                    ),
            ),
        )

        val vm = ThreadViewModel(
            threadId = "env-mac::thr-1",
            coreClient = fixture.client,
            scope = backgroundScope,
            clockMs = { nowMs.get() },
        )

        vm.updateDraftText("run \$")
        val rows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
        assertTrue("Expected live global skill cxc-loop, got $rows", rows.any { it.title == "cxc-loop" })
        assertTrue("Expected built-in skill goat-discipline", rows.any { it.title == "goat-discipline" })
        assertTrue("Expected provider skill provider-review", rows.any { it.title == "provider-review" })
        assertEquals(1, rescanCalls.get())

        // Within 30s TTL -> uses cache, does NOT re-call RPC
        nowMs.set(15_000L)
        vm.updateDraftText("run \$cxc")
        assertEquals(1, rescanCalls.get())
        val filtered = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
        assertEquals(listOf("cxc-loop"), filtered.map { it.title })

        // Select skill -> inserts canonical `$cxc-loop `
        vm.selectPopoverRow(filtered.single())
        assertEquals("run \$cxc-loop ", vm.uiState.value.draftText)
        assertNull(vm.uiState.value.popoverState)

        // Past 30s TTL -> refreshes from live RPC
        nowMs.set(35_000L)
        vm.updateDraftText("\$")
        assertEquals(2, rescanCalls.get())

        // Transient failure must NOT negative-cache for 30s
        val failCalls = AtomicInteger(0)
        val failFixture = createFixture(
            nowMs = { nowMs.get() },
            onRescanSkills = {
                if (failCalls.incrementAndGet() == 1) {
                    M4CResult.Failure(si.goat.mobile.features.settings.M4CServiceError.CoreBindingNotAttached("offline"))
                } else {
                    M4CResult.Success(GlobalSkillsInventoryResult(listOf(GlobalSkillEntry("recovered", "Recovered", "/r", false))))
                }
            },
        )
        val failVm = ThreadViewModel("env-mac::thr-1", failFixture.client, backgroundScope, clockMs = { nowMs.get() })
        failVm.updateDraftText("\$")
        assertEquals(1, failCalls.get())
        failVm.updateDraftText("\$r")
        assertEquals(2, failCalls.get())
        assertTrue(failVm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty().any { it.title == "recovered" })
    }

    // -------------------------------------------------------------------------
    // 2. W5-P0-5: @ Full Mention Menu & Context Wire (<goat_context> + contextRecords)
    // -------------------------------------------------------------------------

    @Test
    fun bareAtShowsCapabilitiesAndCategoriesWithoutFetchingAppsAndShowsUnavailableReason() =
        runTest(UnconfinedTestDispatcher()) {
            val appListCalls = AtomicInteger(0)
            val fileSearchQueries = mutableListOf<String>()
            val fixture = createFixture(
                onListComputerUseApps = {
                    appListCalls.incrementAndGet()
                    M4CResult.Success(ComputerUseAppsResult("thr-1", listOf(ComputerUseAppRecord("Safari", "com.apple.Safari"))))
                },
                onComputerUsePermissions = {
                    M4CResult.Success(
                        ComputerUsePermissionsResult(
                            platform = "macos",
                            state = "missing",
                            accessibility = "denied",
                            screenRecording = "granted",
                            nextStep = "Grant Accessibility in Settings > Computer",
                            checkedAt = 1000L,
                        ),
                    )
                },
                onSearchFiles = { q ->
                    fileSearchQueries += q
                    CoreValueResult.Success(listOf(FileSearchMatchItem("src/My File.kt", "My File.kt", FileEntryKind.FILE, 100)))
                },
            )
            val vm = ThreadViewModel("env-mac::thr-1", fixture.client, backgroundScope)

            vm.updateDraftText("@")
            val popover = requireNotNull(vm.uiState.value.popoverState)
            assertEquals(listOf("Capabilities", "Categories"), popover.sections.map { it.title })
            assertEquals(0, appListCalls.get())
            val computerRow = popover.sections.first().rows.first { it.id == "capability:computer" }
            assertTrue(computerRow.inactive)
            assertTrue(computerRow.description.contains("Grant Accessibility"))
            val phoneRow = popover.sections.first().rows.first { it.id == "capability:phone" }
            assertEquals("[@Phone](capability:phone) ", phoneRow.insertText)

            // @skill:, @app:, @thread: must NEVER invoke searchFiles("skill:...")
            vm.updateDraftText("@skill:cxc")
            vm.updateDraftText("@thread:fix")
            vm.updateDraftText("@app:Saf")
            assertTrue("Non-file prefixes must not hit searchFiles: $fileSearchQueries", fileSearchQueries.isEmpty())
            assertEquals(1, appListCalls.get())

            val appRows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
            assertTrue("Expected Safari in @app: menu, got $appRows", appRows.any { it.title == "Safari" })
            vm.selectPopoverRow(appRows.first { it.title == "Safari" })
            assertEquals("[@Safari](app:com.apple.Safari) ", vm.uiState.value.draftText)

            // Unprefixed 1-char @g must NOT surface model: rows (2-char floor), and backspacing from @app: must NOT leak cached apps
            vm.updateDraftText("@g")
            val oneCharRows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
            assertFalse("1-char unprefixed @ must not surface models", oneCharRows.any { it.id.startsWith("model:") })
            vm.updateDraftText("@Saf")
            val backspacedRows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
            assertFalse("Unprefixed @ must not leak cached @app: rows", backspacedRows.any { it.id.startsWith("app:") })

            // @file: hits searchFiles with stripped query, NEVER leaks model:gpt-5.4 or threads, and inserts canonical markdown link
            fileSearchQueries.clear()
            vm.updateDraftText("@file:My")
            assertEquals(listOf("My"), fileSearchQueries)
            val fileRows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
            assertFalse("@file: must not leak models", fileRows.any { it.id.startsWith("model:") })
            assertFalse("@file: must not leak threads", fileRows.any { it.id.startsWith("thread:") })
            val fileRow = fileRows.first { it.title == "My File.kt" }
            assertEquals("[My File.kt](src/My%20File.kt) ", fileRow.insertText)
            vm.selectPopoverRow(fileRow)
            assertEquals("[My File.kt](src/My%20File.kt) ", vm.uiState.value.draftText)
        }

    @Test
    fun atThreadCallsSearchThreadsAndExcludesSelfAndSideChats() = runTest(UnconfinedTestDispatcher()) {
        val searchQueries = mutableListOf<String>()
        val fixture = createFixture(
            onSearchThreads = { q ->
                searchQueries += q
                CoreValueResult.Success(
                    listOf(
                        ThreadMessageSearchMatch(
                            environmentId = "env-studio",
                            threadId = "thr-remote",
                            messageId = "m1",
                            source = "title",
                            snippet = "Remote parser fix",
                        ),
                    ),
                )
            },
        )
        val vm = ThreadViewModel("env-mac::thr-1", fixture.client, backgroundScope)
        vm.updateDraftText("@thread:parser")
        assertEquals(listOf("parser"), searchQueries)

        val rows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
        assertTrue("Expected remote search match, got $rows", rows.any { it.id.contains("thr-remote") })
        assertFalse("Current thread must be excluded", rows.any { it.id.contains("thr-1") })
        assertFalse("Side chats must be excluded", rows.any { it.id.contains("thr-side") })
    }

    @Test
    fun contextWireCodecExpandsCapabilitiesWithFixedPhoneUriAndSerializesContextRecords() {
        val raw = "Check [@Phone](capability:phone), [@Browser](capability:browser), [@Computer](capability:computer-use), " +
            "and `[@Phone](capability:phone)` with [@Safari](app:com.apple.Safari) and [Thread: Fix parser](thread:thr-42)"
        val prepared = ComposerContextWireCodec.prepareForWire(
            text = raw,
            trackedRecords = listOf(
                ComposerContextWireRecord.App(
                    mentionId = "app_safari",
                    appBundleId = "com.apple.Safari",
                    name = "Safari",
                ),
                ComposerContextWireRecord.Thread(
                    mentionId = "thr_42",
                    threadId = "thr-42",
                    title = "Fix parser",
                ),
                // Unreferenced record must be dropped when token was deleted from draft
                ComposerContextWireRecord.Thread(
                    mentionId = "thr_deleted",
                    threadId = "thr-deleted",
                    title = "Deleted",
                ),
            ),
        )

        assertTrue(prepared.text.contains("[Capability: Phone; ref=capability_phone]"))
        assertTrue(prepared.text.contains("<goat_context version=\"1\">"))
        assertTrue(prepared.text.contains("<context kind=\"capability\" id=\"capability_phone\">"))
        assertTrue(prepared.text.contains("<context kind=\"capability\" id=\"capability_browser\">"))
        assertTrue(prepared.text.contains("<context kind=\"capability\" id=\"capability_computer-use\">"))
        assertFalse("Must never emit broken phone-capability URI", prepared.text.contains("phone-capability/capability_phone"))
        assertTrue("Inline code must remain untouched", prepared.text.contains("`[@Phone](capability:phone)`"))

        assertEquals(2, prepared.contextRecords.size)
        val jsonArr = ComposerContextWireCodec.toJsonArray(prepared.contextRecords)
        assertEquals(2, jsonArr.length())
        assertEquals("app", jsonArr.getJSONObject(0).getString("kind"))
        assertEquals("com.apple.Safari", jsonArr.getJSONObject(0).getString("appBundleId"))
        assertEquals("thread", jsonArr.getJSONObject(1).getString("kind"))
        assertEquals("thr-42", jsonArr.getJSONObject(1).getString("threadId"))
        assertFalse("Local thread must omit machine field", jsonArr.getJSONObject(1).has("machine"))

        // Bare prose filenames (@browser.ts, @phone.kt, @browser/foo) MUST NOT be rewritten
        val prose = "Edit @browser.ts and @phone.kt in @browser/index.ts"
        assertEquals(prose, ComposerContextWireCodec.expandCapabilityMentionsForSend(prose))

        // Code block quoting </goat_context> must never receive injected XML inside the fence
        val withQuotedEnvelope = "```xml\n<goat_context version=\"1\">\n</goat_context>\n```\nUse [@Phone](capability:phone)"
        val expandedQuoted = ComposerContextWireCodec.expandCapabilityMentionsForSend(withQuotedEnvelope)
        assertTrue(expandedQuoted.startsWith("```xml\n<goat_context version=\"1\">\n</goat_context>\n```\nUse [Capability: Phone; ref=capability_phone]"))
        assertTrue(expandedQuoted.endsWith("</goat_context>"))

        // Local thread link must NOT inherit a remote tracked thread's MachineRef, and invalid nodeId is rejected
        val localWithRemoteTracked = ComposerContextWireCodec.collectReferencedContextRecords(
            text = "See [Thread: Local](thread:same-id) and [Thread: Bad](thread:bad%20host:other-id)",
            trackedRecords = listOf(
                ComposerContextWireRecord.Thread("thr_r", "same-id", "Remote", ComposerMachineRef("studio-1", "Mac Studio")),
            ),
        )
        assertEquals(1, localWithRemoteTracked.size)
        val localRec = localWithRemoteTracked.single() as ComposerContextWireRecord.Thread
        assertEquals("same-id", localRec.threadId)
        assertNull("Local thread mention must never leak remote MachineRef", localRec.machine)

        // Passthrough Tab/Bot records must respect code fences and drop unreferenced/deleted mentions
        val fencedPassthrough = ComposerContextWireCodec.collectReferencedContextRecords(
            text = "Quoted `tab_1` in code only",
            trackedRecords = listOf(
                ComposerContextWireRecord.Tab("tab_1", "t-1", "Docs"),
                ComposerContextWireRecord.Bot("bot_1", "b-1", "Shuffle"),
            ),
        )
        assertTrue("Fenced/unreferenced passthrough records must be dropped", fencedPassthrough.isEmpty())
    }

    @Test
    fun sendInputAndCreateSideChatEmitContextRecordsAndGoatContextEnvelope() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val workspaceFlow = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "G", 0, emptyList(), emptyList(), emptyList(), emptyList()))
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val host = PersistedPairedHost(
            environmentId = "env-1",
            label = "Mac",
            nodeId = "n1",
            remoteNoisePubB64 = "pk",
            deviceId = "dev-1",
            relays = listOf("wss://relay.example"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            workspaceFlow = workspaceFlow,
            pairingFlow = MutableStateFlow(si.goat.mobile.core.auth.PairingState.Ready),
            threadFlows = threadFlows,
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host },
            allHostsProvider = { listOf(host) },
            reconnectHostCallback = {},
            ioDispatcher = UnconfinedTestDispatcher(),
            clockMs = { 1000L },
        )
        runtime.activeEnvironmentId = "env-1"
        val actions = LiveGoatCoreClientActions(
            runtime = runtime,
            bridge = bridge,
            workspaceFlow = workspaceFlow,
            threadFlows = threadFlows,
            allHostsProvider = { emptyList() },
            clockMs = { 1000L },
        )

        val records = listOf(
            ComposerContextWireRecord.App(mentionId = "app_1", appBundleId = "com.apple.Safari", name = "Safari"),
            ComposerContextWireRecord.Thread(
                mentionId = "thr_2",
                threadId = "t-remote",
                title = "Studio",
                machine = ComposerMachineRef("studio-1", "Mac Studio"),
            ),
        )
        withContext(ComposerContextWireContext(records)) {
            actions.sendMessageWithOptions(
                threadId = "env-1::thr-1",
                text = "Inspect [@Phone](capability:phone) [@Safari](app:com.apple.Safari) [Thread: Studio](thread:studio-1:t-remote)",
                selection = ComposerSelection(),
                attachments = emptyList(),
            )
        }

        val queued = bridge.listOutboxEntries().single()
        val payload = JSONObject(queued.payloadJson)
        assertTrue(payload.getString("text").contains("<goat_context version=\"1\">"))
        assertTrue(payload.getString("text").contains("<context kind=\"capability\" id=\"capability_phone\">"))
        val wireRecords = payload.getJSONArray("contextRecords")
        assertEquals(2, wireRecords.length())
        assertEquals("com.apple.Safari", wireRecords.getJSONObject(0).getString("appBundleId"))
        assertEquals("studio-1", wireRecords.getJSONObject(1).getJSONObject("machine").getString("nodeId"))

        // Verify LiveGoatCoreClientActions.createSideChat end-to-end emits prompt + contextRecords JSON on wire
        val sideChatBridge = FakeNativeClientBridge().apply {
            rpcResponder = { true to """{"threadId":"side-wire-1"}""" }
        }
        val sideRuntime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            bridge = sideChatBridge,
            workspaceFlow = workspaceFlow,
            pairingFlow = MutableStateFlow(si.goat.mobile.core.auth.PairingState.Ready),
            threadFlows = threadFlows,
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host },
            allHostsProvider = { listOf(host) },
            reconnectHostCallback = {},
            ioDispatcher = UnconfinedTestDispatcher(),
            clockMs = { 1000L },
        )
        sideRuntime.activeEnvironmentId = "env-1"
        sideChatBridge.wakeCallback = { _, _ -> sideRuntime.scheduleDrain() }
        sideRuntime.attachedSockets["env-1"] = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-1", 1L)
        val sideActions = LiveGoatCoreClientActions(
            runtime = sideRuntime,
            bridge = sideChatBridge,
            workspaceFlow = workspaceFlow,
            threadFlows = threadFlows,
            allHostsProvider = { listOf(host) },
            clockMs = { 1000L },
        )
        val (sideResult, sideThreadId) = withContext(ComposerContextWireContext(records)) {
            sideActions.createSideChat("env-1::thr-1", "Side ask [@Phone](capability:phone) [@Safari](app:com.apple.Safari)")
        }
        assertEquals(CoreActionResult.Accepted, sideResult)
        assertEquals("env-1::side-wire-1", sideThreadId)
        val sideRpc = sideChatBridge.sentRpcs.first { it.method == "create_side_chat" }
        val sideParams = JSONObject(sideRpc.paramsJson)
        assertTrue(sideParams.getString("prompt").contains("<goat_context version=\"1\">"))
        assertTrue(sideParams.getString("prompt").contains("<context kind=\"capability\" id=\"capability_phone\">"))
        val sideWireRecords = sideParams.getJSONArray("contextRecords")
        assertEquals(1, sideWireRecords.length())
        assertEquals("com.apple.Safari", sideWireRecords.getJSONObject(0).getString("appBundleId"))
    }

    // -------------------------------------------------------------------------
    // 3. W5-P0-7: / Full Slash Menu (Provider commands + /skill:<name> + plan/fork gates)
    // -------------------------------------------------------------------------

    @Test
    fun providersFrameParsesSlashCommandsSkillsPlanModeAndReservesFork() {
        val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1000L })
        val frame = JSONObject().put(
            "providers",
            JSONArray().put(
                JSONObject()
                    .put("instanceId", "claude-main")
                    .put("driver", "claude")
                    .put("displayName", "Claude")
                    .put("planMode", JSONObject().put("supported", false))
                    .put("showInteractionModeToggle", false)
                    .put(
                        "probe",
                        JSONObject()
                            .put("models", JSONArray().put(JSONObject().put("slug", "claude-opus").put("name", "Opus")))
                            .put(
                                "slashCommands",
                                JSONArray()
                                    .put(JSONObject().put("name", "compact").put("description", "Compact context"))
                                    .put(JSONObject().put("name", "fork").put("description", "Provider fork"))
                                    .put(JSONObject().put("name", "review").put("description", "Review diff")),
                            ),
                    )
                    .put(
                        "workspaceSnapshots",
                        JSONArray().put(
                            JSONObject()
                                .put("cwd", "/repo/goat")
                                .put(
                                    "slashCommands",
                                    JSONArray().put(JSONObject().put("name", "compact").put("description", "Compact ws"))
                                        .put(JSONObject().put("name", "custom").put("description", "Custom ws cmd"))
                                        .put(JSONObject().put("name", "fork").put("description", "Provider fork")),
                                )
                                .put(
                                    "skills",
                                    JSONArray().put(
                                        JSONObject().put("name", "dev-design").put("shortDescription", "UI design").put("enabled", true),
                                    ),
                                ),
                        ),
                    ),
            ),
        )
        catalog.handleProvidersFrame("env-mac", frame)

        val resolved = ProviderSlashCommandParser.resolveFor("env-mac", "claude-main", "claude-opus", "/repo/goat")
        assertFalse("providerOffersPlan must honor host planMode/showInteractionModeToggle", resolved.providerOffersPlan)
        assertTrue(resolved.slashCommands.any { it.name == "custom" })
        assertTrue(resolved.skills.any { it.name == "dev-design" })

        val sections = ComposerTriggerMenuLogic.slashCommands(
            query = "",
            context = SlashCommandContext(
                atMessageStart = true,
                offersBoard = true,
                offersPlanMode = true,
                offersFork = false,
                offersClear = true,
                offersSideChat = true,
                providerCommands = resolved.slashCommands,
            ),
            skills = listOf(
                TriggerCandidate(
                    id = "skill:dev-design",
                    kind = MentionKind.SKILL,
                    title = "dev-design",
                    description = "UI design",
                    insertText = "\$dev-design ",
                ),
            ),
            providerOffersPlan = resolved.providerOffersPlan,
            reservesFork = true,
        )
        val rows = sections.flatMap { it.rows }
        assertTrue("Provider command /custom must appear", rows.any { it.title == "/custom" })
        assertTrue("Skill must appear as /skill:dev-design", rows.any { it.title == "/skill:dev-design" && it.insertText == "\$dev-design " })
        assertFalse("/plan must be hidden when providerOffersPlan=false", rows.any { it.title == "/plan" })
        assertFalse("Provider /fork must be skipped when reservesFork=true", rows.any { it.title == "/fork" })
    }

    // -------------------------------------------------------------------------
    // 4. W5-P0-8: /side & /btw Send-Intercept + Side Chat Slash Gating
    // -------------------------------------------------------------------------

    @Test
    fun sideAndBtwInterceptOnSendAndSideChatGatesSlashCommands() = runTest(UnconfinedTestDispatcher()) {
        val sideChats = mutableListOf<Pair<String, String?>>()
        val sentNormal = mutableListOf<String>()
        val openedThreads = mutableListOf<String>()
        val fixture = createFixture(
            onCreateSideChat = { tid, prompt ->
                sideChats += tid to prompt
                CoreActionResult.Accepted to "env-mac::side-new"
            },
            onSendMessage = { text -> sentNormal += text },
        )

        val vm = ThreadViewModel("env-mac::thr-1", fixture.client, backgroundScope)
        vm.updateDraftText("/side check failing tests")
        vm.sendMessage(onOpenThread = { openedThreads += it })
        assertEquals(listOf("env-mac::thr-1" to "check failing tests"), sideChats)
        assertEquals(listOf("env-mac::side-new"), openedThreads)
        assertTrue("Main thread send must NOT be called for /side", sentNormal.isEmpty())
        assertEquals("", vm.uiState.value.draftText)

        vm.updateDraftText("/btw explain this error")
        vm.sendMessage(onOpenThread = { openedThreads += it })
        assertEquals(2, sideChats.size)
        assertEquals("explain this error", sideChats.last().second)
        assertTrue("Main thread send must NOT be called for /btw", sentNormal.isEmpty())

        // /side with staged attachments must NOT fall through to main thread
        vm.addAttachment("pic.png", si.goat.mobile.features.threads.AttachmentKind.IMAGE, "10 KB")
        vm.updateDraftText("/side with attachment")
        vm.sendMessage(onOpenThread = { openedThreads += it })
        assertTrue("Main thread send must NOT receive literal /side when attachments staged", sentNormal.isEmpty())
        assertEquals("/side with attachment", vm.uiState.value.draftText)
        assertTrue(vm.uiState.value.feedbackMessage.orEmpty().contains("Remove attachments"))

        // Failed createSideChat must preserve draft text
        val failFixture = createFixture(
            onCreateSideChat = { _, _ -> CoreActionResult.Unavailable("Offline") to null },
        )
        val failVm = ThreadViewModel("env-mac::thr-1", failFixture.client, backgroundScope)
        failVm.updateDraftText("/side preserve me")
        failVm.sendMessage(onOpenThread = {})
        assertEquals("/side preserve me", failVm.uiState.value.draftText)

        // Mid-text trigger replacement must swallow one existing space (no double space)
        val (replacedMid, cursorMid) = si.goat.mobile.features.threads.detail.replaceTriggerAtCursor(
            draftText = "run \$cxc later",
            cursorOffset = 8,
            replacement = "\$cxc-loop ",
        )
        assertEquals("run \$cxc-loop later", replacedMid)
        assertEquals("run \$cxc-loop ".length, cursorMid)

        // Inside a side chat thread -> /side, /btw, /fork, /clear must be hidden (also works with unscoped threadId)
        val sideVm = ThreadViewModel("thr-side", fixture.client, backgroundScope)
        assertTrue("Unscoped side chat threadId must resolve isSideChat via metadata", sideVm.uiState.value.isSideChat)
        sideVm.updateDraftText("/")
        val sideSlashTitles = sideVm.uiState.value.popoverState?.sections?.flatMap { it.rows }?.map { it.title }.orEmpty()
        assertFalse("Side chat must hide /side", "/side" in sideSlashTitles)
        assertFalse("Side chat must hide /btw", "/btw" in sideSlashTitles)
        assertFalse("Side chat must hide /fork", "/fork" in sideSlashTitles)
        assertFalse("Side chat must hide /clear", "/clear" in sideSlashTitles)
        assertTrue("Side chat keeps /status", "/status" in sideSlashTitles)
    }

    // -------------------------------------------------------------------------
    // 5. W5-P1-2 (prompt_suggestion), W5-P2-3 (# live PR), Clipboard Paste & Cleanup
    // -------------------------------------------------------------------------

    @Test
    fun promptSuggestionFrameIngestsDismissesPerRunIdAndFillsOnly() = runTest(UnconfinedTestDispatcher()) {
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "G", 0, emptyList(), emptyList(), emptyList(), emptyList())),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { ThreadDetailSnapshot(it, "T", "Mac", "m", false, emptyList()) },
            isConnected = { true },
            clockMs = { 1000L },
        )
        val rawFrame = JSONObject()
            .put("type", "prompt_suggestion")
            .put("subId", "sub-1")
            .put("threadId", "thr-1")
            .put(
                "suggestion",
                JSONObject()
                    .put("text", "Run the unit tests")
                    .put("sourceRunId", "run-1")
                    .put("generatedAt", "2026-12-22T00:00:00Z"),
            )
        assertEquals("prompt_suggestion", frames.handleInboundFrame("env-mac", "sock-1", rawFrame.toString()))
        assertEquals("Run the unit tests", PromptSuggestionFrameStore.get("env-mac", "thr-1")?.text)

        val sentNormal = mutableListOf<String>()
        val fixture = createFixture(onSendMessage = { sentNormal += it })
        val vm = ThreadViewModel("env-mac::thr-1", fixture.client, backgroundScope)
        assertEquals("Run the unit tests", vm.uiState.value.promptSuggestion?.text)

        // Tap chip -> fills draft only, NEVER auto-sends, and dismisses for run-1
        vm.applyPromptSuggestion()
        assertEquals("Run the unit tests", vm.uiState.value.draftText)
        assertTrue(sentNormal.isEmpty())
        assertNull(vm.uiState.value.promptSuggestion)

        // Replay of same sourceRunId stays dismissed
        frames.handleInboundFrame("env-mac", "sock-1", rawFrame.toString())
        assertNull(PromptSuggestionFrameStore.get("env-mac", "thr-1"))

        // New runId shows again
        rawFrame.getJSONObject("suggestion").put("sourceRunId", "run-2").put("text", "Commit changes")
        frames.handleInboundFrame("env-mac", "sock-1", rawFrame.toString())
        assertEquals("Commit changes", PromptSuggestionFrameStore.get("env-mac", "thr-1")?.text)

        // Oversized (>160) or multiline suggestion is rejected
        val invalidFrame = JSONObject()
            .put("type", "prompt_suggestion")
            .put("threadId", "thr-1")
            .put("suggestion", JSONObject().put("text", "line1\nline2").put("sourceRunId", "run-3").put("generatedAt", "2026-12-22T00:00:00Z"))
        frames.handleInboundFrame("env-mac", "sock-1", invalidFrame.toString())
        assertEquals("Commit changes", PromptSuggestionFrameStore.get("env-mac", "thr-1")?.text)
    }

    @Test
    fun hashTriggerQueriesLivePullRequestsAndDeadPanelsAreRemoved() = runTest(UnconfinedTestDispatcher()) {
        val prQueries = mutableListOf<String?>()
        val fixture = createFixture(
            onListPullRequests = { input ->
                prQueries += input.query
                CoreValueResult.Success(
                    PullRequestListResult(
                        viewers = emptyMap(),
                        providers = emptyList(),
                        entries = listOf(
                            PullRequestListEntry(
                                provider = "github",
                                host = "github.com",
                                projectId = "proj-1",
                                projectTitle = "goat",
                                repository = "goat-si/goat",
                                number = 7012,
                                title = "Wire composer triggers",
                                url = "https://github.com/goat-si/goat/pull/7012",
                                author = PullRequestActor("jun", "Jun"),
                                headBranch = "goat2_w5a",
                                baseBranch = "goat2",
                                state = PullRequestState.OPEN,
                                isDraft = false,
                                mergeability = PullRequestMergeability.MERGEABLE,
                                additions = 42,
                                deletions = 7,
                                createdAt = "2026-12-22T00:00:00Z",
                                updatedAt = "2026-12-22T00:00:00Z",
                                viewerReviewRequested = false,
                                labels = emptyList(),
                            ),
                        ),
                        errors = emptyList(),
                        truncated = false,
                        nextCursors = emptyMap(),
                    ),
                )
            },
        )
        val vm = ThreadViewModel("env-mac::thr-1", fixture.client, backgroundScope)
        vm.updateDraftText("review #70")
        assertEquals(listOf("70"), prQueries)
        val rows = vm.uiState.value.popoverState?.sections?.flatMap { it.rows }.orEmpty()
        assertEquals("PR #7012 must not duplicate across workspace and live list", 1, rows.count { it.title.contains("7012") })

        // Clipboard image extraction extracts image URIs cleanly while ignoring plain text
        val imageUri = Uri.parse("content://media/external/images/1")
        val clip = ClipData("pasted", arrayOf("image/png"), ClipData.Item(imageUri))
        assertEquals(listOf(imageUri), extractClipboardImageUris(clip))
        val textClip = ClipData.newPlainText("plain", "hello world")
        assertTrue(extractClipboardImageUris(textClip).isEmpty())

        // Dead OutboxQueueSection & ComposerAutocompletePanel removed from ThreadComposerComponents.kt
        val componentsFile = listOf(
            File("src/main/java/si/goat/mobile/features/threads/detail/ThreadComposerComponents.kt"),
            File("app/src/main/java/si/goat/mobile/features/threads/detail/ThreadComposerComponents.kt"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/detail/ThreadComposerComponents.kt"),
        ).first { it.isFile }
        val src = componentsFile.readText()
        assertFalse("Dead OutboxQueueSection must be removed", src.contains("fun OutboxQueueSection("))
        assertFalse("Dead ComposerAutocompletePanel must be removed", src.contains("fun ComposerAutocompletePanel("))
    }

    // -------------------------------------------------------------------------
    // Fixture helper
    // -------------------------------------------------------------------------

    private data class Fixture(val client: GoatCoreClient)

    private fun createFixture(
        nowMs: () -> Long = { 1000L },
        onRescanSkills: suspend () -> M4CResult<GlobalSkillsInventoryResult> = {
            M4CResult.Success(GlobalSkillsInventoryResult(emptyList()))
        },
        onListComputerUseApps: suspend () -> M4CResult<ComputerUseAppsResult> = {
            M4CResult.Success(ComputerUseAppsResult("thr-1", emptyList()))
        },
        onComputerUsePermissions: suspend () -> M4CResult<ComputerUsePermissionsResult> = {
            M4CResult.Success(ComputerUsePermissionsResult("macos", "granted", "granted", "granted", null, 1000L))
        },
        onSearchFiles: suspend (String) -> CoreValueResult<List<FileSearchMatchItem>> = {
            CoreValueResult.Success(emptyList())
        },
        onSearchThreads: suspend (String) -> CoreValueResult<List<ThreadMessageSearchMatch>> = {
            CoreValueResult.Success(emptyList())
        },
        onListPullRequests: suspend (PullRequestListInput) -> CoreValueResult<PullRequestListResult> = {
            CoreValueResult.Success(PullRequestListResult(emptyMap(), emptyList(), emptyList(), emptyList(), false, emptyMap()))
        },
        onCreateSideChat: suspend (String, String?) -> Pair<CoreActionResult, String?> = { _, _ ->
            CoreActionResult.Accepted to "env-mac::side-1"
        },
        onSendMessage: suspend (String) -> Unit = {},
    ): Fixture {
        val base = PreviewGoatCoreClient()
        val wsFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-mac", "Mac Studio", "Pen"),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "J",
                needsYouCount = 0,
                bots = emptyList(),
                threads = listOf(
                    ThreadSummary(id = "env-mac::thr-1", title = "Current Thread", projectName = "goat", environmentName = "Mac Studio", updatedRelativeLabel = "now", environmentId = "env-mac", threadCwd = "/repo/goat"),
                    ThreadSummary(id = "env-mac::thr-2", title = "Local Parser Thread", projectName = "goat", environmentName = "Mac Studio", updatedRelativeLabel = "1m", environmentId = "env-mac", pullRequestNumber = 7012),
                    ThreadSummary(id = "env-mac::thr-side", title = "Side Question", projectName = "goat", environmentName = "Mac Studio", updatedRelativeLabel = "1m", environmentId = "env-mac"),
                ),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = listOf(HostConnectionSummary("env-mac", "Mac Studio", ConnectionRouteKind.PEN_RELAY, "Pen", isActive = true, isOnline = true)),
            ),
        )
        val mainSnap = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-mac::thr-1",
                title = "Current Thread",
                environmentName = "Mac Studio",
                modelLabel = "gpt-5.4",
                isStreaming = false,
                items = emptyList(),
                composerSelection = ComposerSelection("gpt-5.4", "gpt-5.4", "High", "Code", "codex"),
                availableModels = listOf(
                    ComposerModelOption("gpt-5.4", "gpt-5.4", "Codex", listOf("Low", "High"), listOf("Code", "Plan"), "codex"),
                ),
                projectName = "goat",
                localWorkspaceAvailable = true,
            ),
        )
        val sideSnap = MutableStateFlow<ThreadDetailSnapshot?>(
            mainSnap.value!!.copy(threadId = "env-mac::thr-side", title = "Side Question"),
        )
        val metaFlow = MutableStateFlow(
            mapOf(
                "env-mac::thr-side" to ThreadListItemMetadata(
                    threadId = "env-mac::thr-side",
                    environmentId = "env-mac",
                    sideChatOfThreadId = "thr-1",
                    isSideChat = true,
                ),
            ),
        )
        val fakeSettings: SettingsSuiteService = object : SettingsSuiteService by UnconfiguredSettingsSuiteService() {
            override suspend fun rescanGlobalSkills(
                environmentId: String,
                threadId: String?,
                cwd: String?,
                includeBuiltIn: Boolean?,
            ): M4CResult<GlobalSkillsInventoryResult> = onRescanSkills()

            override suspend fun listComputerUseApps(
                environmentId: String,
                threadId: String,
            ): M4CResult<ComputerUseAppsResult> = onListComputerUseApps()

            override suspend fun computerUsePermissions(
                environmentId: String,
            ): M4CResult<ComputerUsePermissionsResult> = onComputerUsePermissions()
        }
        val client = object :
            GoatCoreClient by base,
            ThreadExtendedActionsClient,
            ThreadsListClient by base,
            LiveViewHostRpc {
            override val workspace: StateFlow<WorkspaceSnapshot> = wsFlow
            override val settingsSuite: SettingsSuiteService = fakeSettings
            override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = metaFlow
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
                if (threadId == "env-mac::thr-side" || threadId == "thr-side") sideSnap else mainSnap

            override suspend fun searchFiles(
                threadId: String?,
                query: String,
                limit: Int,
            ): CoreValueResult<List<FileSearchMatchItem>> = onSearchFiles(query)

            override suspend fun searchThreadMessages(
                environmentIds: List<String>,
                query: String,
            ): CoreValueResult<List<ThreadMessageSearchMatch>> = onSearchThreads(query)

            override suspend fun listPullRequests(
                environmentId: String,
                input: PullRequestListInput,
            ): CoreValueResult<PullRequestListResult> = onListPullRequests(input)

            override suspend fun createSideChat(threadId: String, prompt: String?): Pair<CoreActionResult, String?> =
                onCreateSideChat(threadId, prompt)

            override suspend fun sendMessageWithOptions(
                threadId: String,
                text: String,
                selection: ComposerSelection,
                attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                onSendMessage(text)
                return CoreActionResult.Accepted
            }

            override val liveViewDispatcher: CoroutineDispatcher = UnconfinedTestDispatcher()
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> = CoreValueResult.Failure("unsupported", isUnavailable = true)

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {}
        }
        return Fixture(client)
    }
}
