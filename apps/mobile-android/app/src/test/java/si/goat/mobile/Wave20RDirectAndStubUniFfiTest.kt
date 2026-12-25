package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeFalse
import org.junit.Assume.assumeTrue
import org.junit.Test
import si.goat.mobile.core.ffi.*
import java.io.File
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/**
 * Wave 20-R shims: the export list comes from the Rust sources, so a new, renamed or removed export fails here until
 * the Gradle gate and both source sets follow. The round-trip tests need the native library on the JVM and are
 * skipped without it.
 */
class Wave20RDirectAndStubUniFfiTest {
    private val threadControl: Wave20ThreadControlFfi = DirectWave20ThreadControlUniFfi
    private val composer: Wave20ComposerSubagentFfi = DirectWave20ComposerSubagentUniFfi
    private val usage: Wave20UsageOmittedFfi = DirectWave20UsageOmittedUniFfi
    private val awareness: Wave20AwarenessFfi = DirectWave20AwarenessUniFfi
    private val nativeLoaded: Boolean by lazy { composer.composerIsCurrencyAmount("9.99") != null }

    private val repoRoot: File by lazy {
        generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
            .first { File(it, "apps/mobile-android/app/build.gradle.kts").isFile }
    }
    private val appSrc: File by lazy { File(repoRoot, "apps/mobile-android/app/src") }

    private fun shim(sourceSet: String, name: String): String =
        File(appSrc, "$sourceSet/java/si/goat/mobile/core/ffi/$name").readText()

    private data class RustExport(val owner: String?, val name: String, val isConstructor: Boolean) {
        val marker: String
            get() = when {
                owner == null -> "func_$name"
                isConstructor -> "constructor_${owner.lowercase()}_$name"
                else -> "method_${owner.lowercase()}_$name"
            }
        val kotlinName: String get() = name.replace(Regex("_([a-z0-9])")) { it.groupValues[1].uppercase() }
    }

    private fun rustExports(module: String): List<RustExport> {
        val exports = mutableListOf<RustExport>()
        var exported = false
        var owner: String? = null
        var constructor = false
        File(repoRoot, "crates/goat2-client-ffi/src/$module.rs").forEachLine { line ->
            when {
                line == "#[uniffi::export]" -> exported = true
                exported && line.startsWith("impl ") -> owner = line.removePrefix("impl ").substringBefore(" ")
                line == "}" -> { owner = null; exported = false }
                line.trim() == "#[uniffi::constructor]" -> constructor = true
                exported && line.trimStart().startsWith("pub fn ") -> {
                    exports += RustExport(owner, line.substringAfter("pub fn ").substringBefore("("), constructor)
                    constructor = false
                }
            }
        }
        return exports
    }

    private val modules = mapOf(
        "thread_control_ffi" to "DirectWave20ThreadControlUniFfi.kt",
        "composer_subagent_ffi" to "DirectWave20ComposerSubagentUniFfi.kt",
        "usage_omitted_ffi" to "DirectWave20UsageOmittedUniFfi.kt",
    )

    @Test
    fun gradleGateListsExactlyTheRustExports() {
        for (condition in listOf(
            "missingWave20StandaloneExports.isEmpty()",
            "missingWave20UniFfiExports(sharedPenCoreBindingsFile).isEmpty()",
            "missingWave20StandaloneExports.isNotEmpty()",
        )) {
            assertTrue("build.gradle.kts must still gate on $condition", buildGradle.contains(condition))
        }
        assertTrue(gradleExportsSource.contains("val requiredUniFfiExports = wave20RequiredUniFfiExports + wave21RequiredUniFfiExports"))
        val wave20 = gradleExports("wave20")
        val wave21 = gradleExports("wave21")
        assertEquals(63, wave20.size)
        assertEquals(55, wave21.size)
        val rust = modules.keys.flatMap(::rustExports).map { it.marker }
        assertEquals("Every Wave 20-R export is still in Rust", emptySet<String>(), wave20.toSet() - rust.toSet())
        assertEquals("Every newer export of these modules is in the gate", emptySet<String>(), rust.toSet() - (wave20 + wave21).toSet())
    }

    private val buildGradle by lazy { File(repoRoot, "apps/mobile-android/app/build.gradle.kts").readText() }

    private val gradleExportsSource by lazy { File(repoRoot, "apps/mobile-android/app/uniffi-exports.gradle.kts").readText() }

    private fun gradleExports(wave: String): List<String> {
        val gate = gradleExportsSource.substringAfter("val ${wave}RequiredUniFfiExports = listOf(").substringBefore("\n)")
        return Regex("\"([^\"]+)\"").findAll(gate).map { it.groupValues[1] }.toList()
    }

    @Test
    fun directShimsCallEveryRustExportAndStubsDeclareTheSameOverrides() {
        // Wave 21-R added exports to these modules that no screen calls yet; only the Wave 20-R ones have adapters.
        val adapted = gradleExports("wave20").toSet()
        for ((module, file) in modules) {
            val direct = shim("uniffiDirect", file)
            for (export in rustExports(module).filter { it.marker in adapted }) {
                val k = export.kotlinName
                val call = when {
                    export.owner == null -> "native${k.replaceFirstChar(Char::uppercase)}("
                    export.isConstructor && k == "new" -> "(${export.owner}("
                    export.isConstructor -> "${export.owner}.$k("
                    else -> "handle.$k("
                }
                assertTrue("$file does not call $module::${export.name}", direct.contains(call))
            }
        }
        for (file in modules.values + "DirectWave20AwarenessUniFfi.kt") {
            // Handle bindings are private classes that exist only in uniffiDirect.
            val overrides = Regex("override fun (\\w+)")
            fun declared(text: String) = overrides.findAll(text.substringBefore("\nprivate class "))
                .map { it.groupValues[1] }.toList()
            assertEquals(file, declared(shim("uniffiDirect", file)), declared(shim("uniffiStub", file)))
        }
    }

    @Test
    fun wave20ShimsShareTheCompileModeAndHygieneLimits() {
        val direct = DirectNativeClientUniFfi.IS_DIRECT_COMPILED
        assertEquals(direct, DirectWave20ThreadControlUniFfi.IS_DIRECT_COMPILED)
        assertEquals(direct, DirectWave20ComposerSubagentUniFfi.IS_DIRECT_COMPILED)
        assertEquals(direct, DirectWave20UsageOmittedUniFfi.IS_DIRECT_COMPILED)
        assertEquals(direct, DirectWave20AwarenessUniFfi.IS_DIRECT_COMPILED)

        val shims = modules.values + "DirectWave20AwarenessUniFfi.kt"
        val contracts = shims.map { it.removePrefix("Direct").replace("UniFfi.kt", "Contracts.kt") }
        val mappers = modules.values.map { it.replace("UniFfi.kt", "Mappers.kt") }
        val expected = mapOf("main" to contracts, "uniffiDirect" to shims + mappers, "uniffiStub" to shims)
        val files = expected.flatMap { (set, names) ->
            names.map { File(appSrc, "$set/java/si/goat/mobile/core/ffi/$it") }
        }
        for (file in files) {
            assertTrue("Missing ${file.path}", file.isFile)
            val text = file.readText()
            assertTrue("${file.name} must stay below 800 lines", text.lines().size < 800)
            for (banned in listOf("Class.forName", "java.lang.reflect", "java.util.Base64")) {
                assertFalse("${file.name} must not use $banned", text.contains(banned))
            }
        }
    }

    // ---- Without the native library: stub, or direct shims on a plain JVM ----

    @Test
    fun threadControlAndAwarenessReportUnavailableWithoutTheNativeLibrary() {
        assumeFalse(nativeLoaded)
        assertUnavailable(threadControl.modelSwitchPlan("m", "codex", null, null, null))
        assertUnavailable(threadControl.sanitizeModelOptions("m", "codex", null, null, null))
        assertNull(threadControl.createModelSwitchGuard())
        assertNull(threadControl.createModelSwitchGuardWithTimeouts(1L, 1L))
        assertUnavailable(threadControl.projectThreadControlFold(null, null, null))
        assertNull(threadControl.createThreadControlFoldProjector())
        assertUnavailable(awareness.projectAgentAwarenessJson("{}"))
    }

    @Test
    fun composerSubagentReportsUnavailableWithoutTheNativeLibrary() {
        assumeFalse(nativeLoaded)
        assertNull(composer.classifyThreadChild(childInput("t")))
        assertNull(composer.foldNestedThreadTree(listOf(foldNode("t", "local")), RustThreadFoldOptions(false, 4)))
        assertNull(composer.summarizeMixedFold("p", emptyList()))
        val summary = RustMixedFoldSummary("p", 0, 0, 0, 0, 0, 0, listOf(RustLaunchChildState.WORKING), "")
        assertNull(composer.summarizeMixedFoldWithHostCounts(summary, RustHostChildCounts(1, 1, 0)))
        assertNull(composer.collectTurnThreadTargets(listOf(turnItem())))
        assertUnavailable(composer.keptTurnThreadResultPlace("t", turnItem()))
        assertNull(composer.lookupTurnThreadCardPlace("t", null, null, null, listOf(RustKnownMachineEntry("n", "N")), null))
        assertUnavailable(composer.composerDetectCanonicalTrigger("@a", 2, RustComposerSurface.THREAD))
        assertNull(composer.composerIsCursorInMarkdownCode("a", 1))
        assertNull(composer.composerIsCurrencyAmount("9"))
        assertNull(composer.composerParseMentionQuery("file:a"))
        assertNull(composer.composerShouldFetchComputerUseTargets("app:"))
        assertNull(composer.composerBareAtCategories(true))
        assertNull(composer.composerReplaceCanonicalTrigger("@a", 0, 2, "b", true, true))
        assertNull(composer.composerSerializeFileLink("a.rs"))
        assertUnavailable(composer.composerScoreTriggerText("a", "a", emptyList(), null, 0.5))
        assertNull(composer.composerBuildSlashMenu("", slashContext()))
        assertNull(composer.composerRouteSlashCommand("/side", slashContext()))
        assertNull(composer.composerCanonicalCapabilityUri(RustComposerCapabilityKind.PHONE))
        assertNull(composer.composerExpandCapabilityChips("a"))
        assertUnavailable(prepare(RustComposerSendPath.SEND_INPUT, "a", contextRecord(RustComposerContextRecordKind.APP, "a")))
        assertUnavailable(composer.composerExtractGoatContextForDisplay("a"))
        assertNull(composer.composerCollapseGoatContextForDraft("a"))
        assertNull(composer.composerStripGoatContextEnvelope("a"))
    }

    @Test
    fun aSilentMarkerAndEchoBeforeAnAnswerAreNotShownInAThread() {
        assumeTrue(nativeLoaded)
        val reply = "[SILENT]\nuser\n<USER_REQUEST>\ncheck the build\n</USER_REQUEST>\n\nThe build is green."
        assertFalse(Beta18NoReplySuppression.isSuppressedSettledAssistant(reply))
        assertEquals("The build is green.", ThreadRemoteReportsParser.visibleAssistantReply(reply, streaming = false).trim())
        assertEquals("Plain answer.", ThreadRemoteReportsParser.visibleAssistantReply("Plain answer.", streaming = true))
    }

    @Test
    fun usageOmittedReportsUnavailableWithoutTheNativeLibrary() {
        assumeFalse(nativeLoaded)
        val range = RustDeferredTurnRange("r", 1L, 2L, 1, null, null)
        assertNull(usage.usageCollapseLimitPeers(peers(), RustUsagePeerCollapseScope.SinglePeer("node-1"), null))
        assertUnavailable(usage.usageParseOmittedMachinesJson("{}"))
        assertNull(usage.usageFormatOmittedMachinesNotice(1L, null))
        assertUnavailable(usage.usageParseScopedFleetPayload("e", "l", "{}", "2026-12-16", "2026-12-22", NOW_MS))
        assertUnavailable(usage.usageParsePeerScopedPayload("n", "N", "{}", "2026-12-16", "2026-12-22", NOW_MS))
        assertUnavailable(usage.usageAggregateFleetWithCollapse(fleetInput("{}")))
        assertUnavailable(usage.deferredParseFoldedTurnRangesJson("{}"))
        assertUnavailable(usage.deferredResolveTurnRange(listOf(range), listOf(RustTurnSeqAnchor("r", 1L)), "r"))
        assertUnavailable(usage.deferredPlanReadPage(RustDeferredWorkReadPagePlanInput(threadId = "t", runId = "r", fromSeq = 1L, toSeq = 2L)))
        assertUnavailable(usage.deferredPlanNextReadPage(range, 3L, 2L, true, 1, null, null))
        assertUnavailable(usage.deferredMergePaginatedTurnLinesJson(listOf("{}"), null, null, null, null))
        assertNull(usage.omittedIsSummarizedInputJson("{}"))
        assertUnavailable(usage.omittedParseTurnItemSummaryJson("{}"))
        assertUnavailable(usage.omittedParseGetTurnItemResponseJson("{}", null))
        assertUnavailable(usage.turnDiffParseStatJson("{}", null))
        assertUnavailable(usage.turnDiffCollectStatsFromPageJson("{}"))
        assertNull(usage.fileChangeInlineDiffLineCount(""))
        assertNull(usage.fileChangeExtractFilePatch("", listOf("a"), null))
        assertUnavailable(usage.fileChangeParseInlineDiffJson("{}", emptyList(), null, null, null, false))
    }

    // ---- With the native library: values cross the boundary unchanged (cases from the Rust FFI tests) ----

    @Test
    fun threadControlRoundTrip() {
        assumeTrue(nativeLoaded)
        val plan = ok(
            threadControl.modelSwitchPlan(
                "claude-opus-4-6", "claudeAgent:pro", "codex:work",
                """[{"id":"reasoningEffort","value":"high"},{"id":"unknownOption","value":"x"}]""", DESCRIPTORS,
            ),
        )
        assertEquals("claudeAgent:pro", plan.resolvedProviderInstanceId)
        assertEquals("codex:work", plan.priorProviderInstanceId)
        assertEquals(RustModelSwitchKind.CROSS_PROVIDER, plan.switchKind)
        assertTrue(plan.requiresHandoff)
        assertEquals(listOf("unknownOption"), plan.strippedOptionIds)
        assertEquals("effort", plan.sanitizedOptions.single().id)
        assertEquals(
            RustThreadControlError.MissingProviderInstanceId,
            rejected(threadControl.modelSwitchPlan("claude-opus-4-6", "default", null, null, null)),
        )
        assertTrue(
            ok(threadControl.sanitizeModelOptions("claude-opus-4-6", "default", "claudeAgent:pro", null, null))
                .contains("claudeAgent:pro"),
        )

        val selA = """{"instanceId":"codex","model":"gpt-6.1-sol"}"""
        val selB = """{"instanceId":"claudeAgent","model":"claude-opus-4-6"}"""
        threadControl.createModelSwitchGuard()!!.close()
        threadControl.createModelSwitchGuardWithTimeouts(10_000L, 5_000L)!!.use { guard ->
            assertEquals(
                RustModelSwitchReconcileAction.ADOPT_SNAPSHOT,
                ok(guard.reconcileSnapshot("env:t1", selA, 5L, 1_000L)).action,
            )
            val pending = ok(guard.beginSwitch("env:t1", "req-1", selB, null, 5L, 2_000L))
            assertEquals(RustPendingSwitchPhase.IN_FLIGHT, pending.phase)
            assertEquals(2_000L, pending.startedAtMs)
            assertEquals(pending, ok(guard.pendingSwitch("env:t1")))
            val held = ok(guard.reconcileSnapshot("env:t1", selA, 5L, 2_500L))
            assertEquals(RustModelSwitchReconcileAction.HOLD_PENDING_STALE_BASELINE, held.action)
            assertTrue(held.snappedBackPrevented)
            val confirmed = ok(guard.confirmSwitch("env:t1", "req-1", 6L, 3_000L))
            assertEquals(RustSwitchConfirmOutcome.AWAITING_HOST_ECHO, confirmed.outcome)
            assertEquals(6L, confirmed.pending?.minConfirmSeq)
            assertNull(ok(guard.reconcileSnapshot("env:t1", selB, 6L, 3_500L)).pending)
            ok(guard.beginSwitch("env:t1", "req-2", selA, null, 6L, 4_000L))
            val failed = ok(guard.failSwitch("env:t1", "req-2", "open request"))
            assertEquals(RustSwitchFailOutcome.ROLLED_BACK, failed.outcome)
            assertEquals("open request", failed.errorMessage)
            assertTrue(ok(guard.effectiveSelectionJson("env:t1"))!!.contains("claude-opus-4-6"))
            assertTrue(ok(guard.clearThread("env:t1")))
            assertNull(ok(guard.pendingSwitch("env:t1")))
            ok(guard.clearAll())
        }

        threadControl.createThreadControlFoldProjector()!!.use { projector ->
            ok(projector.applyCheckpointFoldJson(FOLD, CARD))
            ok(projector.applyCardOverlayJson(CARD))
            val before = ok(projector.snapshot())
            assertEquals(4L, before.queueRevision)
            assertEquals("i-q1", before.visibleQueuedInputs.single().inputId)
            assertEquals(RustStartHoldReasonKind.UnownedTurn, before.startHold?.reason)
            assertEquals(RustSwitchBlockerKind.START_HOLD, before.switchBlocker.primaryKind)
            assertEquals(2L, ok(projector.applyEventsJson("[$RUN_FINISHED,$REQUEST_OPENED]")))
            val after = ok(projector.snapshot())
            assertEquals(listOf("ship build"), after.openResendItems.single().heldInputTexts)
            assertEquals("req-q1", after.openRunlessRequests.single().requestId)
            assertEquals(after, ok(threadControl.projectThreadControlFold(FOLD, CARD, "[$RUN_FINISHED,$REQUEST_OPENED]")))
            ok(projector.reset())
            ok(projector.applyEventJson(REQUEST_OPENED))
            assertEquals("req-q1", ok(projector.snapshot()).allOpenRequests.single().requestId)
            assertTrue(rejected(projector.applyEventsJson("nope")) is RustThreadControlError.InvalidJson)
        }
    }

    @Test
    fun childFoldAndTurnCardsRoundTrip() {
        assumeTrue(nativeLoaded)
        val delegated = childInput("child-task").copy(
            launchedByKind = "launch", launchedByVia = "delegate_task",
            launchedByThreadId = "root-1", launchedByEnvironmentId = "local",
        )
        val kind = composer.classifyThreadChild(delegated)!!
        assertEquals(RustThreadChildKind.SUBAGENT, kind.kind)
        assertEquals(RustSubagentOrigin.REMOTE_DELEGATED, kind.subagentOrigin)

        val launched = childInput("child-launch").copy(
            launchedByKind = "launch", launchedByVia = "thread_launch", launchedByThreadId = "root-1",
        )
        val fold = composer.foldNestedThreadTree(
            listOf(
                foldNode("root-1", "local"),
                foldNode("child-launch", "local").copy(classification = launched, isRunning = true),
                foldNode("child-task", "peer-2").copy(classification = delegated, hasPendingInput = true),
            ),
            RustThreadFoldOptions(includeActiveLocalSubagents = false, maxIndentDepth = 4),
        )!!
        assertEquals(listOf("local:root-1"), fold.rootScopedIds)
        assertEquals(2, fold.nestedChildren.size)
        assertEquals(RustLaunchChildState.WORKING, fold.stateById["local:child-launch"])
        val summary = fold.summaries.single()
        assertEquals(listOf(1, 1, 1, 1), listOf(summary.subthreadCount, summary.subagentCount, summary.running, summary.needsYou))
        assertEquals(summary, composer.summarizeMixedFold("local:root-1", fold.nestedChildren))
        assertEquals(5, composer.summarizeMixedFoldWithHostCounts(summary, RustHostChildCounts(5, 2, 1))!!.dots.size)

        val target = composer.collectTurnThreadTargets(listOf(turnItem()))!!.single()
        assertEquals("tool-1", target.sourceItemId)
        assertEquals(RustTurnThreadCardVia.LAUNCH, target.via)
        val hydrated = turnItem().copy(
            outputOmitted = false,
            outputJson = """{"threadId":"t-remote","peerNodeId":"studio-1","host":"Mac Studio"}""",
        )
        val place = ok(composer.keptTurnThreadResultPlace("t-remote", hydrated))!!
        assertEquals(RustKeptThreadPlace("Mac Studio", "studio-1"), place)
        assertNull(ok(composer.keptTurnThreadResultPlace("other", hydrated.copy(outputJson = null))))
        val lookup = composer.lookupTurnThreadCardPlace(
            "t-remote", place.host, place.nodeId, "local-1", listOf(RustKnownMachineEntry("studio-1", "Mac Studio")), null,
        )!!
        assertEquals("goat2-remote:studio-1:t-remote", lookup.threadId)
    }

    @Test
    fun composerRoundTrip() {
        assumeTrue(nativeLoaded)
        val draft = "👋 안녕 @app:Saf"
        val trigger = ok(composer.composerDetectCanonicalTrigger(draft, draft.length, RustComposerSurface.THREAD))!!
        assertEquals(RustCanonicalTriggerKind.MENTION, trigger.kind)
        assertEquals(RustCanonicalMentionPrefix.APP, trigger.mentionPrefix)
        assertEquals(draft.length, trigger.rangeEndUtf16)
        assertNull(ok(composer.composerDetectCanonicalTrigger("plain", 5, RustComposerSurface.THREAD)))
        assertEquals(
            "👋 안녕 X ",
            composer.composerReplaceCanonicalTrigger(draft, trigger.rangeStartUtf16, trigger.rangeEndUtf16, "X", true, true)!!.text,
        )
        assertEquals(RustCanonicalMentionPrefix.FILE, composer.composerParseMentionQuery("file:a")!!.prefix)
        assertEquals(true, composer.composerShouldFetchComputerUseTargets(trigger.rawQuery))
        assertEquals(false, composer.composerIsCursorInMarkdownCode("hello @file:a", 13))
        assertEquals(5, composer.composerBareAtCategories(true)!!.size)
        assertEquals("[a&#91;1&#93;.rs](dir/a%5B1%5D.rs)", composer.composerSerializeFileLink("dir/a[1].rs"))
        assertTrue(ok(composer.composerScoreTriggerText("rev", "review", listOf("r"), null, 0.5)) != null)
        assertNull(ok(composer.composerScoreTriggerText("zzz", "review", emptyList(), null, 0.5)))

        val item = composer.composerBuildSlashMenu("rev", slashContext())!!.first()
        assertEquals("/review", item.label)
        assertTrue(item.isProviderCommand)
        assertEquals(
            RustComposerSlashRoute.OpenSideChat("explain this"),
            composer.composerRouteSlashCommand("/side explain this", slashContext()),
        )

        val phoneUri = "goat-context://v1/phone-capability/capability_phone"
        assertEquals(phoneUri, composer.composerCanonicalCapabilityUri(RustComposerCapabilityKind.PHONE))
        val prepared = ok(
            prepare(
                RustComposerSendPath.SEND_INPUT, "Inspect [Phone]($phoneUri) and [Safari](goat-context://v1/app/app_1)",
                contextRecord(RustComposerContextRecordKind.APP, "app_1").copy(label = "Safari", alwaysAttach = false),
            ),
        )
        assertEquals(1, prepared.contextRecordCount)
        assertEquals(listOf(RustComposerCapabilityKind.PHONE), prepared.capabilities)
        assertTrue(ok(composer.composerExtractGoatContextForDisplay(prepared.text))!!.text.contains("[Phone]"))
        val collapsed = composer.composerCollapseGoatContextForDraft(prepared.text)!!
        assertTrue(collapsed.contains("[@Phone](capability:phone)"))
        assertEquals("plain", composer.composerExpandCapabilityChips("plain"))
        assertFalse(composer.composerStripGoatContextEnvelope(prepared.text)!!.contains("<goat_context"))
        assertEquals(
            RustComposerContextError.MultipleBotTargets,
            rejected(
                prepare(
                    RustComposerSendPath.GOAT_BOT_SEND, "hi",
                    contextRecord(RustComposerContextRecordKind.BOT, "b1"), contextRecord(RustComposerContextRecordKind.BOT, "b2"),
                ),
            ),
        )
    }

    @Test
    fun usageCollapseRoundTrip() {
        assumeTrue(nativeLoaded)
        val collapsed = usage.usageCollapseLimitPeers(peers(), RustUsagePeerCollapseScope.AllEnvironments, "en_US")!!
        assertEquals(peers().first(), collapsed.visiblePeers.single())
        assertEquals(listOf(19, 11, 8), listOf(collapsed.collapsedCount, collapsed.collapsedOnlineCount, collapsed.collapsedOfflineCount))
        assertEquals(7L, ok(usage.usageParseOmittedMachinesJson("""{"omittedMachines":7}""")))
        assertTrue(rejected(usage.usageParseOmittedMachinesJson("""{"omittedMachines":true}""")) is RustUsageOmittedError.InvalidInput)
        assertEquals("조회하지 않은 머신: 7대", usage.usageFormatOmittedMachinesNotice(7L, "ko_KR"))

        val single = ok(usage.usageParseScopedFleetPayload("hub-env", "Studio", FLEET, "2026-12-16", "2026-12-22", NOW_MS))
        assertEquals(RustFleetLedgerStatus.READY, single.status)
        assertEquals(4L, single.omittedMachines)
        assertEquals(listOf(RustMachineLedgerStatus.REPORTING), single.machines.map { it.status }.distinct())
        val peer = ok(usage.usageParsePeerScopedPayload("node-1", "Mini", FLEET, "2026-12-16", "2026-12-22", NOW_MS))
        assertEquals(RustPeerScopedUsageStatus.READY, peer.status)
        val aggregate = ok(usage.usageAggregateFleetWithCollapse(fleetInput(FLEET)))
        assertEquals(20_000L, aggregate.totals?.totalTokens)
        assertEquals("Machines not asked: 4", aggregate.omittedNoticeLocalized)
        assertEquals(collapsed.collapsedCount, aggregate.peerCollapse.collapsedCount)
    }

    @Test
    fun deferredWorkAndDiffRoundTrip() {
        assumeTrue(nativeLoaded)
        val page = """{"foldedTurns":[{"runId":"run-7","fromSeq":20,"toSeq":25,"omittedItems":4}],"lines":[]}"""
        val ranges = ok(usage.deferredParseFoldedTurnRangesJson(page))
        val anchors = listOf(RustTurnSeqAnchor("run-7", 26L))
        val range = ok(usage.deferredResolveTurnRange(ranges, anchors, "run-7:steer:1"))!!
        assertEquals(listOf(20L, 25L), listOf(range.fromSeq, range.toSeq))
        assertNull(ok(usage.deferredResolveTurnRange(emptyList(), emptyList(), "none")))
        val plan = ok(
            usage.deferredPlanReadPage(
                RustDeferredWorkReadPagePlanInput(
                    threadId = "hub-1::goat2-remote:peer-mac:thr-99", runId = "run-7", fromSeq = 20L, toSeq = 25L,
                    remoteMachineName = "Mac Mini",
                ),
            ),
        )
        assertEquals(26L, plan.before)
        assertEquals(6, plan.limit)
        assertEquals("peer-mac", plan.remoteMachineNodeId)
        val long = RustDeferredTurnRange("run-7", 20L, 1000L, 900, null, null)
        val cursor = ok(usage.deferredPlanNextReadPage(long, 1001L, 501L, true, 1, null, null))!!
        assertEquals(listOf(501L, 481L), listOf(cursor.before, cursor.limit.toLong()))
        val merged = ok(
            usage.deferredMergePaginatedTurnLinesJson(
                listOf(
                    """{"lines":[{"seq":24,"runId":"run-7","item":{"id":"b"}}]}""",
                    """{"lines":[{"seq":21,"runId":"run-7","item":{"id":"a"}}]}""",
                ),
                50, "run-7", 20L, 25L,
            ),
        )
        assertEquals(listOf(21L, 24L), listOf(merged.oldestSeq, merged.newestSeq))

        assertEquals(true, usage.omittedIsSummarizedInputJson("""{"truncated":true,"summary":"12 KB"}"""))
        val item = ok(usage.omittedParseTurnItemSummaryJson("""{"type":"dynamic_tool","id":"dt-1","toolName":"search","outputOmitted":true}"""))
        assertEquals(RustParsedTurnItemKind.DYNAMIC_TOOL, item.kind)
        assertTrue(item.needsLazyFetch)
        val detail = ok(
            usage.omittedParseGetTurnItemResponseJson(
                """{"turnItem":{"body":{"type":"command_execution","input":"cargo test","output":"ok","exitCode":0}}}""",
                "command_execution",
            ),
        )
        assertEquals(RustHydratedTurnItemStatus.LOADED, detail.status)
        assertEquals(0, detail.exitCode)

        val checkpoint = """{"type":"checkpoint","files":[{"path":"a.rs"}],"filesTotal":{"count":5,"additions":30,"deletions":4}}"""
        assertEquals("\u00b1 5 files +30 \u22124", ok(usage.turnDiffParseStatJson(checkpoint, "run-7"))?.fullLabel)
        val stats = """{"lines":[{"seq":1,"type":"item.completed","runId":"r1","item":$checkpoint}]}"""
        assertEquals(5, ok(usage.turnDiffCollectStatsFromPageJson(stats)).single().fileCount)

        val patch = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,2 @@\n line1\n+line2\n"
        assertEquals(2, usage.fileChangeInlineDiffLineCount(patch))
        val found = checkNotNull(usage.fileChangeExtractFilePatch(patch, listOf("src/a.rs"), null))
        assertTrue(found.matched && "+line2" in found.patch)
        assertEquals(false, usage.fileChangeExtractFilePatch(patch, listOf("src/other.rs"), null)?.matched)
        val change = """{"type":"file_change","fileName":"src/a.rs","patch":"${patch.replace("\n", "\\n")}"}"""
        val diff = ok(usage.fileChangeParseInlineDiffJson(change, emptyList(), null, null, 400, false))
        assertEquals(RustFileChangeInlineDiffStatus.LOADED, diff.status)
        assertEquals(2, diff.hunkLineCount)
    }

    @Test
    fun awarenessRoundTrip() {
        assumeTrue(nativeLoaded)
        val request = """{"schemaVersion":1,"payload":{"environmentId":"env-1","nowMs":1000}}"""
        val rollup = ok(awareness.projectAgentAwarenessJson(request))
        assertTrue(rollup, rollup.contains("\"schemaVersion\":1") && rollup.contains("\"sheetRows\":[]"))
        assertEquals(
            RustAgentAwarenessError.UnsupportedSchemaVersion(99),
            rejected(awareness.projectAgentAwarenessJson(request.replace("\"schemaVersion\":1", "\"schemaVersion\":99"))),
        )
        assertTrue(rejected(awareness.projectAgentAwarenessJson("nope")) is RustAgentAwarenessError.InvalidJson)
    }

    // ---- Fixtures ----

    private fun assertUnavailable(outcome: RustFfiOutcome<*, *>) = assertEquals(RustFfiOutcome.Unavailable, outcome)

    private fun <T> ok(outcome: RustFfiOutcome<T, *>): T = when (outcome) {
        is RustFfiOutcome.Ok -> outcome.value
        else -> throw AssertionError("expected Ok, got $outcome")
    }

    private fun <E> rejected(outcome: RustFfiOutcome<*, E>): E = when (outcome) {
        is RustFfiOutcome.Rejected -> outcome.error
        else -> throw AssertionError("expected Rejected, got $outcome")
    }

    private fun prepare(path: RustComposerSendPath, text: String, vararg records: RustComposerContextRecordInput) =
        composer.composerPrepareMessageForSend(path, text, records.toList(), RustComposerSendSerializeOptions(true))

    private fun contextRecord(kind: RustComposerContextRecordKind, id: String) =
        RustComposerContextRecordInput(kind = kind, mentionId = id, primaryId = "primary-$id", alwaysAttach = true)

    private fun childInput(id: String) = RustThreadChildClassificationInput(
        threadId = id,
        isProviderNative = false,
        isPinned = false,
        organizedParentMode = RustOrganizedParentMode.UNSPECIFIED,
    )

    private fun foldNode(id: String, machine: String) = RustThreadFoldNodeInput(
        scopedId = "$machine:$id", rawThreadId = id, machineId = machine, classification = childInput(id),
        isArchived = false, isSnoozed = false, isSettled = false, hasPendingApproval = false, hasPendingInput = false,
        hasChildAttention = false, isRunning = false, isUnreadOrWoke = false, updatedAtMs = 500L,
        hostChildRunning = 0, hostChildNeedsYou = 0,
    )

    private fun turnItem() = RustTurnThreadItemInput(
        runId = "r1", itemId = "tool-1", itemType = "dynamic_tool", status = "completed",
        toolName = "goat_thread_launch", inputJson = """{"title":"Remote Build"}""",
        outputJson = """{"threadId":"t-remote"}""", outputOmitted = true,
    )

    private fun slashContext() = RustComposerSlashContext(
        surface = RustComposerSurface.THREAD, hasThread = true, atMessageStart = true, canOpenModel = true,
        canOpenStatus = true, offersBoard = true, allowInteractionMode = true, providerOffersPlan = true,
        offersSideChat = true, offersFork = true, reservesFork = true, offersClear = true, offersUsageLimits = true,
        hasCompactableConversation = true, providerDriver = "claude",
        providerCommands = listOf(RustProviderSlashCommandInput("review", "Code review")),
        skills = listOf(RustSlashSkillInput("goat2", "GOAT 2", "Develop GOAT 2", listOf("dev"))),
    )

    private fun peers() = (1..20).map {
        RustUsagePeerLimitCard("node-$it", "Machine $it", "hub-env", online = it <= 12, stale = it > 12, hasLimitReadings = it == 1)
    }

    private fun fleetInput(raw: String) = RustFleetUsageCollapseInput(
        hubPayloads = listOf(RustFleetHubUsageInput("hub-env", "Studio", raw)),
        pairedNodeMappings = listOf(RustPairedNodeMapping("hub-node", "hub-env")),
        peers = peers(), collapseScope = RustUsagePeerCollapseScope.AllEnvironments,
        sinceDay = "2026-12-16", untilDay = "2026-12-22", nowEpochMs = NOW_MS, localeTag = "en",
    )

    private companion object {
        const val NOW_MS = 1_766_365_200_000L
        const val DESCRIPTORS =
            """[{"type":"select","id":"effort","label":"Reasoning","role":"reasoning","options":[{"id":"low","label":"Low"},{"id":"high","label":"High"}]}]"""
        const val FOLD =
            """{"activeRunId":"run-1","activeRunInputIds":["i-run"],"activeRunReachedEngine":false,"queuedInputs":[{"inputId":"i-run","text":"ship build","mode":"followup","source":{"kind":"user"}},{"inputId":"i-q1","text":"follow up","mode":"followup","source":{"kind":"user"}}],"heldInputs":[],"openRequests":[]}"""
        const val CARD =
            """{"queueRevision":4,"startHold":{"runId":"run-1","reason":"unowned_turn","nativeTurnId":"nt-7"}}"""
        const val RUN_FINISHED =
            """{"type":"run.finished","runId":"run-1","outcome":"unknown","at":"2026-12-21T15:00:00Z"}"""
        const val REQUEST_OPENED =
            """{"type":"request.opened","requestId":"req-q1","runId":null,"kind":"question","summary":"Which branch?","at":"2026-12-21T15:00:05Z"}"""
        const val AGG =
            """{"eventCount":2,"inputTokens":10000,"cacheReadTokens":0,"cacheWriteTokens":0,"outputTokens":10000,"reasoningTokens":0,"totalTokens":20000,"estimatedCostUsd":1.25,"effectiveCostUsd":1.25,"pricedEventCount":2,"unpricedEventCount":0}"""
        const val BUCKET =
            """{"totals":$AGG,"byProvider":[{"provider":"claude","aggregate":$AGG,"sessionCount":1}],"byModel":[{"provider":"claude","model":"claude-opus-4-6","aggregate":$AGG}],"byDay":[{"day":"2026-12-21","provider":"claude","aggregate":$AGG,"sessionCount":1}],"bySession":[{"sessionId":"s1"}]}"""
        const val FLEET =
            """{"usageLedger":{"today":$BUCKET,"week7d":$BUCKET,"month30d":$BUCKET,"all":$BUCKET},"usageLedgerScope":{"omittedMachines":4,"machines":[{"machine":{"nodeId":"hub-node","name":"Studio"},"status":"reporting","totals":{"week7d":$AGG}},{"machine":{"nodeId":"node-1","name":"Mini"},"status":"reporting","totals":{"week7d":$AGG}}]}}"""
    }
}
