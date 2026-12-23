package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.push.RustDiagnosticsCollector
import si.goat.mobile.core.push.RustDiagnosticSeverity
import si.goat.mobile.core.push.RustDismissDirective
import si.goat.mobile.core.push.RustIncomingNotification
import si.goat.mobile.core.push.RustNotificationActionKind
import si.goat.mobile.core.push.RustNotificationCategory
import si.goat.mobile.core.push.RustNotificationCoordinator
import si.goat.mobile.core.push.RustNotificationPrivacyMode
import si.goat.mobile.core.push.RustNotificationSource
import si.goat.mobile.core.push.RustNotificationTap
import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.core.push.RustRegisterPushInput
import si.goat.mobile.core.push.RustTapRouteOutcome
import si.goat.mobile.core.push.RustDiagnosticsAndNotificationBridge
import si.goat.mobile.features.artifacts.ArtifactExporter
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.artifacts.RustWave2ArtifactStoreHandle
import si.goat.mobile.features.artifacts.RustWave2ArtifactsAdapter
import si.goat.mobile.features.library.BotNotes
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.MemoryDocument
import si.goat.mobile.features.library.MemoryEntryDraft
import si.goat.mobile.features.library.MemoryFile
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.features.library.RustMemoryBucket
import si.goat.mobile.features.library.RustMemoryEntry
import si.goat.mobile.features.library.RustMemoryEntryKind
import si.goat.mobile.features.library.RustMemoryScope
import si.goat.mobile.features.library.RustMemoryStoreBridge
import si.goat.mobile.features.library.memory.MemoryController
import si.goat.mobile.features.library.memory.MemoryLoad
import si.goat.mobile.features.library.projects.sanitizeAccountError
import si.goat.mobile.features.usage.RustWave2UsageAndQueueOpsHandle
import si.goat.mobile.features.usage.RustWave2UsageQueueAdapter
import si.goat.mobile.features.usage.UsageFormatting
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetSnapshot
import si.goat.mobile.features.usage.widget.sanitizeWidgetDeepLink
import si.goat.mobile.navigation.CompactJson
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.RustDeepLinkDispatchOutcome
import si.goat.mobile.navigation.RustDeepLinkRouterBridge
import si.goat.mobile.navigation.RustWave2ConversationFindHandle
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.threadRefFor
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * Focused regression and contract tests for Wave-Arch-Android-MIG11-18:
 * - Direct UniFFI handle bridges (MemoryStoreHandle, DeepLinkRouterHandle,
 *   DiagnosticsCollectorHandle, NotificationCoordinatorHandle)
 * - Zero-reflection R8-safe Wave-2 adapters (ArtifactStoreHandle, UsageAndQueueOpsHandle,
 *   ConversationFindHandle, wire_rich_ffi helpers)
 * - Build-7 P0 safeguards and PAR-14 notification quick-reply/privacy invariants.
 */
class WaveArchAndroidMig1118Test {

    @Before
    fun setUp() {
        ArtifactInvalidationEpochStore.resetForTesting()
        RustWave2ArtifactsAdapter.resetForTests()
        RustWave2UsageQueueAdapter.resetForTests()
        RustWave2WireAndFindAdapter.resetForTests()
    }

    @After
    fun tearDown() {
        ArtifactInvalidationEpochStore.resetForTesting()
        RustWave2ArtifactsAdapter.resetForTests()
        RustWave2UsageQueueAdapter.resetForTests()
        RustWave2WireAndFindAdapter.resetForTests()
    }

    @Test
    fun memoryStoreHandle_hydratesSearchesQueuesEditsAndDetectsConflicts() {
        val store = RustMemoryStoreBridge.open("env-mac")
        store.hydrateEntries(
            entries = listOf(
                RustMemoryEntry(
                    entryId = "mem/prefs.md",
                    environmentId = "env-mac",
                    bucket = RustMemoryBucket.Shared,
                    scope = RustMemoryScope.WORKSPACE,
                    kind = RustMemoryEntryKind.PREFERENCE,
                    title = "Editor Prefs",
                    content = "Use 2 spaces for Kotlin",
                    tags = listOf("style"),
                    revision = "rev-1",
                    updatedAtMs = 1_000L,
                    readOnly = false,
                ),
                RustMemoryEntry(
                    entryId = "bots/goat/notes.md",
                    environmentId = "env-mac",
                    bucket = RustMemoryBucket.Bot("goat"),
                    scope = RustMemoryScope.PERSONAL,
                    kind = RustMemoryEntryKind.FACT,
                    title = "Bot Notes",
                    content = "Shipped Beta 6",
                    tags = listOf("release"),
                    revision = "rev-2",
                    updatedAtMs = 2_000L,
                    readOnly = false,
                ),
            ),
            incomplete = false,
            incompleteReason = null,
        )

        assertEquals(listOf("goat"), store.knownBotIds())
        store.setSearchState(
            bucketFilter = null,
            scope = RustMemoryScope.ALL,
            kindFilter = null,
            query = "Kotlin",
        )
        assertEquals(1, store.listEntries().size)
        assertEquals("mem/prefs.md", store.listEntries().single().entryId)

        val queued = store.queueEdit(
            entryId = "mem/prefs.md",
            expectedRevision = "rev-1",
            draft = MemoryEntryDraft(
                title = "Editor Prefs",
                content = "Use 4 spaces for Kotlin",
                tags = listOf("style"),
            ),
            nowMs = 3_000L,
        )
        assertEquals("mem/prefs.md", queued.entryId)
        assertEquals("rev-1", queued.expectedRevision)

        val conflictThrown = runCatching {
            store.queueEdit(
                entryId = "mem/prefs.md",
                expectedRevision = "stale-rev",
                draft = MemoryEntryDraft("Editor Prefs", "bad", emptyList()),
                nowMs = 4_000L,
            )
        }.isFailure
        assertTrue("Stale expectedRevision must be rejected", conflictThrown)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun memoryController_preservesBuild7P0ConcurrentMemoryLoadWithoutStallingOnSlowStatus() = runTest {
        val fakeClient = object : GoatMemoryClient {
            override suspend fun memoryStatus(environmentId: String): MemoryStatus? {
                delay(10_000L) // simulates missing/slow memory_status frame
                return null
            }

            override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> =
                listOf(MemoryFile(path = "USER.md", bytes = 42L, hasConflict = false))

            override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument =
                MemoryDocument(path = path, content = "# Memory", bytes = 8L)

            override suspend fun listBotNotes(environmentId: String): BotNotes =
                BotNotes(notes = emptyList(), truncated = false)
        }

        val controller = MemoryController(fakeClient, "env-mac", this)
        controller.load()
        testScheduler.advanceTimeBy(300L)
        testScheduler.runCurrent()

        val ready = controller.state as? MemoryLoad.Ready
        assertNotNull("Files must load within 250ms grace even if status never arrives", ready)
        assertEquals(1, ready!!.files.size)
        assertNull(ready.status)
        controller.cancel()
    }

    @Test
    fun deepLinkRouterHandle_parsesBlocksUnsafeAndBuffersColdStartLinks() {
        val router = RustDeepLinkRouterBridge.createRouter(maxEntries = 4)
        assertFalse(router.isReady())

        val first = router.submitUrl("goat2://threads/env-1/thr-9", receivedAtMs = 100L)
        assertTrue(first is RustDeepLinkDispatchOutcome.Buffered)
        assertEquals(1, router.pendingCount())

        // Duplicate URL before ready deduplicates cleanly.
        val dup = router.submitUrl("goat2://threads/env-1/thr-9", receivedAtMs = 105L)
        assertTrue(dup is RustDeepLinkDispatchOutcome.Deduplicated)
        assertEquals(1, router.pendingCount())

        // External approval, untrusted https host, double-encoded traversal, and dangerous schemes fail closed.
        assertTrue(runCatching { router.submitUrl("goat2://approve/req-1", 110L) }.isFailure)
        assertTrue(runCatching { router.submitUrl("javascript:alert(1)", 115L) }.isFailure)
        assertFalse(RustDeepLinkRouterBridge.validateUrlSecurity("https://evil.com/inbox"))
        assertFalse(RustDeepLinkRouterBridge.validateUrlSecurity("goat2://threads/%252e%252e/thr-1"))
        assertNull(GoatDeepLink.parse("goat2://approve/req-1"))
        assertEquals(GoatDeepLink.Tab(WorkspaceTab.INBOX), GoatDeepLink.parse("goat2://inbox"))

        val drained = router.markReady()
        assertTrue(router.isReady())
        assertEquals(1, drained.size)
        assertEquals(0, router.pendingCount())

        val immediate = router.submitUrl("goat2://inbox", receivedAtMs = 200L)
        assertTrue(immediate is RustDeepLinkDispatchOutcome.Immediate)
    }

    @Test
    fun diagnosticsCollectorHandle_redactsSecretsEnforcesRingCapacityAndSanitizesAccountErrors() {
        val collector: RustDiagnosticsCollector = RustDiagnosticsAndNotificationBridge.createDiagnosticsCollector(maxEntries = 2)
        val rawSecret = "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig token=sk-secret-12345"
        val redacted = RustDiagnosticsAndNotificationBridge.redactDiagnosticText(rawSecret)
        assertFalse("JWT must be scrubbed", redacted.contains("eyJhbGciOiJIUzI1NiJ9"))
        assertFalse("Token value must be scrubbed", redacted.contains("sk-secret-12345"))

        val accountSanitized = sanitizeAccountError(IllegalStateException("Auth failed: $rawSecret"))
        assertFalse(accountSanitized.contains("eyJhbGciOiJIUzI1NiJ9"))
        assertFalse(accountSanitized.contains("sk-secret-12345"))

        collector.record(1L, RustDiagnosticSeverity.INFO, "push", "msg 1", emptyMap())
        collector.record(2L, RustDiagnosticSeverity.WARN, "push", "msg 2 $rawSecret", mapOf("token" to "topsecret"))
        collector.record(3L, RustDiagnosticSeverity.ERROR, "push", "msg 3", emptyMap())

        assertEquals(2, collector.entries().size)
        assertEquals(1L, collector.droppedCount())
        assertFalse(collector.entries().first().message.contains("sk-secret-12345"))
        assertTrue(collector.exportSupportBundleJson("2.0.0", "android", 999L).contains("\"platform\":\"android\""))
    }

    @Test
    fun notificationCoordinatorHandle_enforcesSafeGenericPrivacyDedupDismissAndTapRouting() {
        val coord: RustNotificationCoordinator = RustDiagnosticsAndNotificationBridge.createNotificationCoordinator(coalesceWindowMs = 5_000L)

        val reg = coord.registerPushToken(
            RustRegisterPushInput(
                deviceId = "dev-1",
                bundleId = "si.goat.goat2.native",
                platform = RustPushPlatform.FCM,
                pushToken = "fcm-token-abc",
                apsEnvironment = null,
                appVersion = "2.0.0",
                notificationsEnabled = true,
                updatedAtMs = 1_000L,
            ),
        )
        assertTrue(reg.changed)
        assertEquals(1L, reg.record.generation)

        val incoming = RustIncomingNotification(
            eventId = "ev-1",
            source = RustNotificationSource.REMOTE_PUSH,
            category = RustNotificationCategory.NEEDS_APPROVAL,
            environmentId = "env-1",
            threadId = "thr-1",
            botId = null,
            requestId = "req-1",
            rawTitle = "Secret Repo",
            rawSubtitle = null,
            rawBody = "Approve deploy with Bearer tok-999",
            badgeCount = 3,
        )
        val firstDecision = coord.evaluateIncoming(incoming, RustNotificationPrivacyMode.SAFE_GENERIC, nowMs = 2_000L)
        assertEquals(RustNotificationActionKind.DISPLAY, firstDecision.action)
        assertNotNull(firstDecision.projected)
        assertFalse("SafeGeneric must not leak raw title/body", firstDecision.projected!!.body.contains("tok-999"))
        assertFalse(firstDecision.projected!!.title.contains("Secret Repo"))

        val dupDecision = coord.evaluateIncoming(incoming, RustNotificationPrivacyMode.SAFE_GENERIC, nowMs = 2_100L)
        assertEquals(RustNotificationActionKind.IGNORE, dupDecision.action)

        val dismissAction = coord.evaluateDismiss(
            RustDismissDirective(
                eventId = "dismiss-env-1-thr-1-thread_read-10",
                environmentId = "env-1",
                threadId = "thr-1",
                requestId = "req-1",
                sequence = 10L,
                badgeCount = 0,
            ),
        )
        assertEquals(RustNotificationActionKind.DISMISS_EXISTING, dismissAction)
        // Second distinct dismiss on same (host, thread) with higher monotonic sequence must also apply.
        val secondDismiss = coord.evaluateDismiss(
            RustDismissDirective(
                eventId = "dismiss-env-1-thr-1-request_resolved-req-2-11",
                environmentId = "env-1",
                threadId = "thr-1",
                requestId = "req-2",
                sequence = 11L,
                badgeCount = 0,
            ),
        )
        assertEquals(RustNotificationActionKind.DISMISS_EXISTING, secondDismiss)
        // Stale or duplicate dismiss sequence must be ignored.
        assertEquals(
            RustNotificationActionKind.IGNORE,
            coord.evaluateDismiss(
                RustDismissDirective("dismiss-stale-10", "env-1", "thr-1", null, 10L, 0),
            ),
        )

        val tap = RustNotificationTap(
            notificationId = "tap-1",
            category = RustNotificationCategory.NEEDS_APPROVAL,
            environmentId = "env-1",
            threadId = "thr-1",
            botId = null,
            requestId = "req-1",
        )
        assertEquals(
            RustTapRouteOutcome.DeferredCatalogNotReady,
            coord.routeTapWithCatalog(tap, knownEnvironmentIds = emptyList(), catalogReady = false),
        )
        // P1-3: When catalogReady == true and env is unknown, route strips env safely rather than deferring.
        val unknownEnvRouted = coord.routeTapWithCatalog(
            tap.copy(notificationId = "tap-unknown-env"),
            knownEnvironmentIds = listOf("other-env"),
            catalogReady = true,
        ) as? RustTapRouteOutcome.Routed
        assertNotNull(unknownEnvRouted)
        assertNull(unknownEnvRouted!!.environmentId)

        val routed = coord.routeTapWithCatalog(tap, knownEnvironmentIds = listOf("env-1"), catalogReady = true)
        assertTrue(routed is RustTapRouteOutcome.Routed)
    }

    @Test
    fun wave2ArtifactsAdapter_resolvesExportSpecsTracksEpochsAndEnforcesVersionConflicts() {
        val limits = RustWave2ArtifactsAdapter.defaultCacheLimits()
        assertEquals(32, limits.maxDetailsPerEnv)
        assertEquals(16, limits.maxTextsPerEnv)

        val spec = RustWave2ArtifactsAdapter.resolveExportSpec("../Notes/main.kt", "code")
        assertEquals("kt", spec.extension)
        assertEquals("text/plain", spec.mimeType)
        assertFalse(spec.filename.contains(".."))

        val export = ArtifactExporter.export(
            ArtifactRecord("art-1", "report.html", "html", 1, "v1", 10L, 10L),
            "<p>ok</p>",
            standaloneHtml = true,
        )
        assertEquals("report.html", export.fileName)
        assertEquals("text/html", export.mimeType)
        assertTrue(export.text.startsWith("<!doctype html>"))

        val store: RustWave2ArtifactStoreHandle = RustWave2ArtifactsAdapter.createStore()
        assertEquals(0L, store.epochForEnvironment("env-1"))
        assertNull(store.getTextEnvelope("env-1", "art-1", "v2", "sha2"))
        val changed = store.applyArtifactChangedEvent(
            environmentId = "env-1",
            eventJson = """{"type":"artifact_updated","subId":"s1","artifact":{"artifactId":"art-1","title":"Doc","kind":"markdown","latestVersion":2,"latestVersionId":"v2","updatedAtMs":20,"createdAtMs":10},"deleted":false}""",
            nowMs = 50L,
        )
        assertEquals(1, changed.schemaVersion)
        assertEquals(1L, changed.epoch)
        assertTrue(store.putText("env-1", "art-1", "v2", "sha2", "line1\nline2\nline3", 60L))
        val textEnv = store.getTextEnvelope("env-1", "art-1", "v2", "sha2")
        assertNotNull(textEnv)
        assertTrue(textEnv!!.payloadJson.contains("line1"))
        assertEquals(2L, store.removeArtifact("env-1", "art-1"))

        val frame = store.buildCreateFrame(
            reqId = "r1",
            clientRequestId = "crq-1",
            paramsJson = """{"title":"Spec","kind":"markdown","text":"# hi"}""",
        )
        assertEquals(1, frame.schemaVersion)
        assertEquals("artifact_create", frame.method)
        assertTrue("An owner phone may create artifacts (phone_policy.rs OwnerScopes)", frame.phoneAllowed)
        assertEquals("artifact_create", RustWave2ArtifactsAdapter.validateWireFrame(frame.payloadJson, phoneOnly = false).method)
    }

    @Test
    fun wave2UsageQueueAdapter_normalizesProvidersComputesCountdownSanitizesWidgetAndBuildsFrames() {
        assertEquals(1, RustWave2UsageQueueAdapter.schemaVersion())
        assertEquals("claude", RustWave2UsageQueueAdapter.normalizeProviderKind("claudeAgent"))
        assertEquals("codex", RustWave2UsageQueueAdapter.normalizeProviderKind("openai"))
        assertNull(RustWave2UsageQueueAdapter.normalizeProviderKind("unknown-xyz"))

        val cd = RustWave2UsageQueueAdapter.calculateResetCountdown(
            resetsAtRfc3339 = null,
            resetsAtEpochMs = 1_000_000L + 3_900_000L, // +1h 5m
            nowEpochMs = 1_000_000L,
            observedAtEpochMs = 1_000_000L,
            windowDurationMins = 300,
        )
        assertEquals("1h 5m", cd.durationLabel)
        assertEquals("↻ 1h 5m", cd.quotaResetSuffix)
        assertEquals(3_900_000L, cd.delayMs)
        assertEquals("↻ 1h 5m", UsageFormatting.formatResetCountdown(1_000_000L + 3_900_000L, 1_000_000L))

        assertEquals("goat2://settings/usage?tab=limits", sanitizeWidgetDeepLink("goat2://settings/usage?tab=limits"))
        assertEquals("", sanitizeWidgetDeepLink("goat2://settings/../usage"))
        assertEquals("", sanitizeWidgetDeepLink("javascript://settings/usage"))

        val snap = SubscriptionUsageWidgetSnapshot.unpaired("goat2://settings/usage?tab=limits")
        val roundTrip = SubscriptionUsageWidgetSnapshot.fromJson(snap.toJson())
        assertEquals(snap, roundTrip)

        val handle: RustWave2UsageAndQueueOpsHandle = RustWave2UsageQueueAdapter.createHandle()
        val envSummary = handle.recordEnvironmentUsageJson(
            environmentId = "env-1",
            label = "Mac Studio",
            rawLedgerJson = """{"today":{"totals":{"totalTokens":42000,"effectiveCostUsd":0.95,"eventCount":4}}}""",
            sinceDay = "2026-12-20",
            untilDay = "2026-12-20",
            nowEpochMs = 1_797_768_000_000L,
            fallbackLimitsJson = null,
        )
        assertEquals(1, envSummary.schemaVersion)
        assertEquals(1, handle.trackedEnvironmentCount())
        val fleet = handle.fleetUsageSummaryJson(null, 1_797_768_000_000L)
        assertTrue(fleet.payloadJson.contains("42000"))

        val built = handle.buildClientFrameJson("memory_search", """{"query":"rust","limit":10}""")
        assertEquals(1, built.schemaVersion)
        assertEquals("memory_search", built.frameType)
        assertTrue(built.frameJson.contains("\"type\":\"memory_search\""))
        assertTrue(built.frameJson.contains("\"query\":\"rust\""))
    }

    @Test
    fun wave2WireAndFindAdapter_coversAllFiveWireHelpersAndConversationFindFencing() {
        // 1. wire_parse_host_scoped_id_json: BOTH standard `<env>::<tid>` AND length-prefixed `::$<len>:<env><tid>`
        val standard = RustWave2WireAndFindAdapter.parseHostScopedId("env-1::thr-42")
        assertTrue(standard.isScoped)
        assertEquals("env-1", standard.environmentId)
        assertEquals("thr-42", standard.threadId)
        assertEquals("env-1::thr-42", standard.canonicalId)

        val escaped = RustWave2WireAndFindAdapter.parseHostScopedId("::\$6:a::b::thr-42")
        assertTrue(escaped.isScoped)
        assertEquals("a::b::", escaped.environmentId)
        assertEquals("thr-42", escaped.threadId)
        assertEquals("::\$6:a::b::thr-42", escaped.canonicalId)
        assertEquals("thr-42", RustWave2WireAndFindAdapter.unwrapThreadId("::\$6:a::b::thr-42", "a::b::"))
        assertEquals("thr-42", RustWave2WireAndFindAdapter.unwrapThreadId("env-1::thr-42", "env-1"))
        val ref = threadRefFor(
            "env-1::thr-42",
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected,
                activeEnvironmentName = null,
                accountInitial = "G",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
            ),
        )
        assertEquals("env-1", ref.environmentId)
        assertEquals("thr-42", ref.threadId)
        assertTrue(RustWave2WireAndFindAdapter.parseHostScopedIdJson("bad\u0000id").contains("\"ok\":false"))

        // 2. wire_classify_rpc_error_json
        val errJson = RustWave2WireAndFindAdapter.classifyRpcErrorJson(
            """{"schemaVersion":1,"rawMessage":"connection timed out","code":"timeout","httpStatus":504}""",
        )
        assertTrue(errJson.contains("\"ok\":true"))
        assertTrue(errJson.contains("\"retryable\":true"))

        // 3. wire_format_relative_time_json
        val relJson = RustWave2WireAndFindAdapter.formatRelativeTimeJson(
            iso = "2026-12-20T12:00:00Z",
            nowMs = 1_797_768_180_000L, // +3 min
        )
        assertTrue(relJson.contains("\"ok\":true"))
        assertTrue(relJson.contains("3m"))

        // 4. wire_redact_diagnostics_text & valid-JSON wire_redact_diagnostics_json
        val scrubbed = RustWave2WireAndFindAdapter.redactDiagnosticsText("Authorization: Bearer super-secret-xyz")
        assertFalse(scrubbed.contains("super-secret-xyz"))
        val scrubbedJson = RustWave2WireAndFindAdapter.redactDiagnosticsJson("""{"token":"secret-val","ok":true}""")
        val parsedRedacted = CompactJson.parseObject(scrubbedJson)
        assertNotNull("Redacted JSON must remain valid JSON", parsedRedacted)
        assertEquals("[redacted]", parsedRedacted!!["token"])

        // 5. wire_sort_priority_threads_json (requires environmentId & threadId)
        val prioJson = RustWave2WireAndFindAdapter.sortPriorityThreadsJson(
            """{"schemaVersion":1,"nowMs":10000,"candidates":[{"environmentId":"env-1","threadId":"t1","runtimeStatus":"running","updatedAtMs":1000},{"environmentId":"env-1","threadId":"t2","hasPendingApprovals":true,"updatedAtMs":900}],"holds":{}}""",
        )
        assertTrue(prioJson.contains("\"ok\":true"))
        assertTrue(prioJson.contains("env-1::t2"))

        // 6. ConversationFindHandle generation fencing (`outcome`: `stale_ignored` vs `applied`, `radiusUtf16`)
        val find: RustWave2ConversationFindHandle = RustWave2WireAndFindAdapter.createConversationFindHandle()
        assertEquals(1, find.schemaVersion())
        val t1 = find.beginHistorySearchJson("""{"schemaVersion":1,"payload":{"query":"alpha","limit":20}}""", immediate = true)
        assertTrue(t1.contains("\"generation\":1"))
        val t2 = find.beginHistorySearchJson("""{"schemaVersion":1,"payload":{"query":"beta","limit":20}}""", immediate = true)
        assertTrue(t2.contains("\"generation\":2"))
        val stale = find.applyHistorySearchResponseJson(1L, """{"threads":[{"id":"old"}]}""", null)
        assertTrue(stale.contains("\"outcome\":\"stale_ignored\""))
        val fresh = find.applyHistorySearchResponseJson(2L, """{"threads":[{"id":"new"}]}""", null)
        assertTrue(fresh.contains("\"outcome\":\"applied\""))
        assertTrue(find.extractSnippetJson("hello alpha beta gamma", "beta", radiusUtf16 = 12).contains("beta"))
    }
}
