package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientSurfaces
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustComposerDraftsBackend
import si.goat.mobile.core.ffi.RustConversationCacheBackend
import si.goat.mobile.core.ffi.RustNotesStoreBackend
import si.goat.mobile.core.rpc.NativeComposerDraftRecord
import si.goat.mobile.core.rpc.NativeThreadBaselineRecord
import si.goat.mobile.features.notes.LiveNotesWireCodec
import si.goat.mobile.features.notes.NoteDocumentItem
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteOutboxState
import si.goat.mobile.features.notes.NoteRevocationReason
import si.goat.mobile.features.notes.NoteRevokedEnvironmentTombstone
import si.goat.mobile.features.notes.NoteSentEdit
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.NoteWriteOutcome
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.notes.NoteConflictChoice
import si.goat.mobile.features.notes.NoteDelivery
import si.goat.mobile.features.notes.NoteEdit
import si.goat.mobile.features.notes.NotesOutboxRegistry

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveWireAndroid2Test {

    // -------------------------------------------------------------------------
    // Fake UniFFI handles mirroring exact LANE-RS-2 Rust method & field shapes
    // -------------------------------------------------------------------------

    enum class FakeReasoningEffort { LOW, MEDIUM, HIGH, MAX }
    enum class FakeInteractionMode { DEFAULT, PLAN, REVIEW, STEER }
    enum class FakeCacheReadClass { REQUIRED, SPECULATIVE }
    enum class FakeCacheWriteClass { ESSENTIAL, OPTIONAL }
    enum class FakeNoteOutboxState { PENDING, CONFLICT }
    enum class FakeRevokedEnvReason { WS4401, ROOM_REVOKED, SEALED_KEY_LOST, ENVIRONMENT_REMOVED }

    data class FakeDraftKey(val environmentId: String, val scopeId: String)

    data class FakeModelSelection(
        val providerInstanceId: String,
        val modelId: String,
        val reasoningEffort: FakeReasoningEffort?,
        val interactionMode: FakeInteractionMode,
    )

    data class FakeDraftState(
        val key: FakeDraftKey,
        val text: String,
        val attachmentPaths: List<String> = emptyList(),
        val updatedAtMs: Long = 1_766_200_000_000L,
        val attachments: List<Any> = emptyList(),
        val modelSelection: FakeModelSelection? = null,
        val replyToMessageId: String? = null,
        val editingOutboxEntryId: String? = null,
        val editSessionId: Long? = null,
    )

    internal class FakeRustComposerOutboxHandle : RustComposerDraftsBackend {
        val drafts = mutableListOf<FakeDraftState>()
        private var storedSticky: ComposerSelection? = null
        var flushCalls = 0
        var setStickyCalls = 0
        val clearedKeys = mutableListOf<FakeDraftKey>()

        override fun listDrafts(): List<NativeComposerDraftRecord> = drafts.map { d ->
            NativeComposerDraftRecord(
                environmentId = d.key.environmentId,
                scopeId = d.key.scopeId,
                text = d.text,
                attachmentPaths = d.attachmentPaths,
                updatedAtMs = d.updatedAtMs,
                modelSelection = d.modelSelection?.let { m ->
                    ComposerSelection(
                        modelId = m.modelId,
                        modelLabel = m.modelId,
                        providerInstanceId = m.providerInstanceId,
                        mode = m.interactionMode.name.lowercase(),
                        effort = m.reasoningEffort?.name?.lowercase().orEmpty(),
                    )
                },
                replyToMessageId = d.replyToMessageId,
                editingOutboxEntryId = d.editingOutboxEntryId,
                editSessionId = d.editSessionId,
            )
        }

        override fun getStickyModelSelection(): ComposerSelection? = storedSticky

        override fun setStickyModelSelection(selection: ComposerSelection?) {
            setStickyCalls += 1
            storedSticky = selection
        }

        override fun clearDraft(environmentId: String, scopeId: String, preserveModelSelection: Boolean, nowMs: Long) {
            val key = FakeDraftKey(environmentId, scopeId)
            clearedKeys.add(key)
            drafts.removeAll { it.key == key }
        }

        override fun flushDrafts() {
            flushCalls += 1
        }
    }

    data class FakeCachedDelta(val seq: Long, val payload: ByteArray)

    data class FakeCachedScope(
        val scope: String,
        val baselineSeq: Long,
        val baseline: ByteArray,
        val deltas: List<FakeCachedDelta> = emptyList(),
        val cursorSeq: Long = baselineSeq,
        val generation: Long = 1L,
    )

    internal class FakeRustConversationCache : RustConversationCacheBackend {
        var currentGeneration = 3L
        val scopes = linkedMapOf<String, FakeCachedScope>()
        val loadedReadClasses = mutableListOf<String>()
        val savedWriteClasses = mutableListOf<String>()

        override fun loadThreadBaseline(
            environmentId: String,
            threadId: String,
            required: Boolean,
        ): NativeThreadBaselineRecord? {
            loadedReadClasses.add(if (required) "REQUIRED" else "SPECULATIVE")
            val canonical = "$environmentId:$threadId"
            val raw = scopes[canonical]
                ?: scopes[JSONArray().put(environmentId).put(threadId).toString()]
                ?: return null
            return NativeThreadBaselineRecord(
                scope = raw.scope,
                baselineSeq = raw.baselineSeq,
                baseline = raw.baseline,
                deltas = raw.deltas.map { it.seq to it.payload },
                cursorSeq = raw.cursorSeq,
                generation = raw.generation,
            )
        }

        override fun saveThreadBaseline(
            environmentId: String,
            threadId: String,
            seq: Long,
            payload: ByteArray,
            essential: Boolean,
        ): Long {
            savedWriteClasses.add(if (essential) "ESSENTIAL" else "OPTIONAL")
            val canonical = "$environmentId:$threadId"
            scopes[canonical] = FakeCachedScope(
                scope = canonical,
                baselineSeq = seq,
                baseline = payload.copyOf(),
                cursorSeq = seq,
                generation = currentGeneration,
            )
            return currentGeneration
        }
    }

    data class FakeFfiNoteOutboxWrite(
        val environmentId: String,
        val path: String,
        val title: String?,
        val body: String,
        val status: String?,
        val tags: List<String>,
        val baseRevision: String?,
        val nowMs: Long,
    )

    data class FakeFfiNoteOutboxEntry(
        val environmentId: String,
        val path: String,
        val title: String?,
        val body: String,
        val status: String?,
        val tags: List<String>,
        val baseRevision: String?,
        val localUpdatedAtMs: Long,
        val state: FakeNoteOutboxState,
        val conflictRemoteJson: String?,
        val inFlight: Boolean,
    )

    data class FakeFfiRevokedEnvTombstone(
        val environmentId: String,
        val reason: FakeRevokedEnvReason,
        val revokedAtMs: Long,
        val active: Boolean,
        val generation: Long,
    )

    class FakeRustNotesStoreHandle(
        val openedFromShellCache: Boolean = true,
    ) : RustNotesStoreBackend {
        private val entries = linkedMapOf<Pair<String, String>, FakeFfiNoteOutboxEntry>()
        private val inFlightSentTs = mutableMapOf<Pair<String, String>, Long>()
        private val revoked = linkedMapOf<String, FakeFfiRevokedEnvTombstone>()
        val callLog = mutableListOf<String>()

        fun resetInFlightOnShellReopen() {
            callLog.add("reopenWithShellCache")
            for ((k, v) in entries.entries.toList()) {
                if (v.inFlight) {
                    entries[k] = v.copy(inFlight = false)
                }
            }
            inFlightSentTs.clear()
        }

        fun rawEntriesForTest(environmentId: String?): List<FakeFfiNoteOutboxEntry> =
            entries.values
                .filter { environmentId == null || it.environmentId == environmentId }
                .sortedWith(compareBy({ it.localUpdatedAtMs }, { it.environmentId }, { it.path }))

        private fun FakeFfiNoteOutboxEntry.toRow(): NoteOutboxRow {
            val st = NoteStatus.entries.firstOrNull { it.wireName == status?.lowercase() }
            val cur = conflictRemoteJson?.takeIf { it.isNotBlank() }?.let { LiveNotesWireCodec.deserializeNoteDocument(path, it) }
            val infl = if (inFlight) NoteSentEdit(body, st, baseRevision, localUpdatedAtMs) else null
            return NoteOutboxRow(
                environmentId = environmentId,
                path = path,
                body = body,
                status = st,
                baseRevision = baseRevision,
                localUpdatedAt = localUpdatedAtMs,
                state = if (state == FakeNoteOutboxState.CONFLICT) NoteOutboxState.CONFLICT else NoteOutboxState.PENDING,
                current = cur,
                inFlight = infl,
            )
        }

        override fun enqueueNoteOutbox(
            environmentId: String,
            path: String,
            title: String?,
            body: String,
            status: NoteStatus?,
            tags: List<String>,
            baseRevision: String?,
            nowMs: Long,
        ): NoteOutboxRow {
            callLog.add("enqueueNoteOutbox:$environmentId:$path")
            val tomb = revoked[environmentId]
            if (tomb != null && (tomb.active || nowMs <= tomb.revokedAtMs)) {
                throw IllegalStateException("environment `$environmentId` revoked")
            }
            val key = environmentId to path
            val prev = entries[key]
            val nextTs = if (prev == null) nowMs else maxOf(nowMs, prev.localUpdatedAtMs + 1L)
            val entry = FakeFfiNoteOutboxEntry(
                environmentId = environmentId,
                path = path,
                title = title ?: prev?.title,
                body = body,
                status = status?.wireName ?: prev?.status,
                tags = tags,
                baseRevision = if (prev != null) prev.baseRevision else baseRevision,
                localUpdatedAtMs = nextTs,
                state = prev?.state ?: FakeNoteOutboxState.PENDING,
                conflictRemoteJson = prev?.conflictRemoteJson,
                inFlight = prev?.inFlight == true,
            )
            entries[key] = entry
            return entry.toRow()
        }

        override fun listNoteOutbox(environmentId: String?): List<NoteOutboxRow> {
            callLog.add("listNoteOutbox:${environmentId ?: "*"}")
            return rawEntriesForTest(environmentId).map { it.toRow() }
        }

        override fun rawPreservedTitleAndTags(environmentId: String, path: String): Pair<String?, List<String>> {
            val raw = entries[environmentId to path]
            return raw?.title to raw?.tags.orEmpty()
        }

        override fun markNoteOutboxInFlight(environmentId: String, path: String): NoteOutboxRow {
            callLog.add("markNoteOutboxInFlight:$environmentId:$path")
            if (revoked[environmentId]?.active == true) {
                throw IllegalStateException("environment revoked")
            }
            val key = environmentId to path
            val cur = entries[key] ?: throw NoSuchElementException("missing $key")
            if (cur.state == FakeNoteOutboxState.CONFLICT || cur.inFlight) {
                throw IllegalStateException("already in-flight or conflicted")
            }
            val updated = cur.copy(inFlight = true)
            entries[key] = updated
            inFlightSentTs[key] = cur.localUpdatedAtMs
            return updated.toRow()
        }

        override fun ackNoteOutbox(
            environmentId: String,
            path: String,
            sentUpdatedAtMs: Long,
            newRevision: String,
        ): NoteOutboxRow? {
            callLog.add("ackNoteOutbox:$environmentId:$path:$sentUpdatedAtMs:$newRevision")
            val key = environmentId to path
            val cur = entries[key] ?: return null
            val ft = inFlightSentTs[key]
            if (cur.state != FakeNoteOutboxState.PENDING || !cur.inFlight || ft != sentUpdatedAtMs || cur.localUpdatedAtMs < sentUpdatedAtMs) {
                return cur.toRow()
            }
            inFlightSentTs.remove(key)
            if (cur.localUpdatedAtMs == sentUpdatedAtMs) {
                entries.remove(key)
                return null
            }
            val updated = cur.copy(baseRevision = newRevision, inFlight = false)
            entries[key] = updated
            return updated.toRow()
        }

        override fun markNoteOutboxConflict(
            environmentId: String,
            path: String,
            remoteJson: String,
        ): NoteOutboxRow {
            callLog.add("markNoteOutboxConflict:$environmentId:$path")
            val key = environmentId to path
            val cur = entries[key] ?: throw NoSuchElementException("missing $key")
            inFlightSentTs.remove(key)
            val updated = cur.copy(
                state = FakeNoteOutboxState.CONFLICT,
                inFlight = false,
                conflictRemoteJson = remoteJson,
            )
            entries[key] = updated
            return updated.toRow()
        }

        override fun resolveNoteOutboxConflict(
            environmentId: String,
            path: String,
            keepMine: Boolean,
            newBaseRevision: String?,
        ): NoteOutboxRow? {
            callLog.add("resolveNoteOutboxConflict:$environmentId:$path:$keepMine")
            val key = environmentId to path
            val cur = entries[key] ?: throw NoSuchElementException("missing $key")
            if (cur.state != FakeNoteOutboxState.CONFLICT) {
                throw IllegalStateException("entry not in conflict")
            }
            if (!keepMine) {
                entries.remove(key)
                return null
            }
            val updated = cur.copy(
                baseRevision = newBaseRevision,
                state = FakeNoteOutboxState.PENDING,
                conflictRemoteJson = null,
                inFlight = false,
            )
            entries[key] = updated
            return updated.toRow()
        }

        override fun removeNoteOutbox(environmentId: String, path: String) {
            callLog.add("removeNoteOutbox:$environmentId:$path")
            inFlightSentTs.remove(environmentId to path)
            entries.remove(environmentId to path)
        }

        override fun revokeEnvironment(
            environmentId: String,
            reason: NoteRevocationReason,
            nowMs: Long,
        ): NoteRevokedEnvironmentTombstone {
            val ffiReason = FakeRevokedEnvReason.valueOf(reason.ffiEnumName)
            callLog.add("revokeEnvironment:$environmentId:${ffiReason.name}")
            val prev = revoked[environmentId]
            val isAct = ffiReason == FakeRevokedEnvReason.WS4401 || ffiReason == FakeRevokedEnvReason.ROOM_REVOKED
            val tomb = FakeFfiRevokedEnvTombstone(
                environmentId = environmentId,
                reason = ffiReason,
                revokedAtMs = if (prev == null) nowMs else maxOf(prev.revokedAtMs, nowMs),
                active = isAct || (prev?.active == true),
                generation = (prev?.generation ?: 0L) + 1L,
            )
            revoked[environmentId] = tomb
            entries.keys.filter { it.first == environmentId }.forEach {
                entries.remove(it)
                inFlightSentTs.remove(it)
            }
            return NoteRevokedEnvironmentTombstone(tomb.environmentId, reason, tomb.revokedAtMs, tomb.active, tomb.generation)
        }

        override fun reinstateEnvironment(environmentId: String): NoteRevokedEnvironmentTombstone? {
            callLog.add("reinstateEnvironment:$environmentId")
            val prev = revoked[environmentId] ?: return null
            val updated = prev.copy(active = false)
            revoked[environmentId] = updated
            return NoteRevokedEnvironmentTombstone(
                updated.environmentId,
                NoteRevocationReason.fromFfiName(updated.reason.name),
                updated.revokedAtMs,
                updated.active,
                updated.generation,
            )
        }

        override fun isEnvironmentRevoked(environmentId: String): Boolean {
            callLog.add("isEnvironmentRevoked:$environmentId")
            return revoked[environmentId]?.active == true
        }
    }

    // -------------------------------------------------------------------------
    // Deliverable 1: ComposerOutboxHandle v2 drafts + sticky model + ConversationCache baseline LRU
    // -------------------------------------------------------------------------

    @Test
    fun composerOutboxV2DraftsStickyModelAndFlushWireDirectlyToRustHandle() = runTest {
        val fakeComposer = FakeRustComposerOutboxHandle()
        fakeComposer.drafts.add(
            FakeDraftState(
                key = FakeDraftKey("env-mac", "thr-42"),
                text = "Ship RS-2 wire-up tonight",
                attachmentPaths = listOf("/tmp/spec.md"),
                updatedAtMs = 1_766_200_123_000L,
                modelSelection = FakeModelSelection(
                    providerInstanceId = "google",
                    modelId = "gemini-4-neon",
                    reasoningEffort = FakeReasoningEffort.HIGH,
                    interactionMode = FakeInteractionMode.PLAN,
                ),
                replyToMessageId = "msg-9",
                editingOutboxEntryId = "obx-7",
                editSessionId = 11L,
            ),
        )
        val surfaces = LiveGoatCoreClientSurfaces()
        // P1-2: Early collector captures pendingThreadDrafts before attaching/refreshing
        val earlyFlow = surfaces.pendingThreadDrafts
        surfaces.attachRustComposerDraftsForTest(fakeComposer)

        val drafts = surfaces.listComposerDrafts()
        assertEquals(1, drafts.size)
        val d = drafts.single()
        assertEquals("env-mac", d.environmentId)
        assertEquals("thr-42", d.scopeId)
        assertEquals("Ship RS-2 wire-up tonight", d.text)
        assertEquals(listOf("/tmp/spec.md"), d.attachmentPaths)
        assertEquals("google", d.modelSelection?.providerInstanceId)
        assertEquals("gemini-4-neon", d.modelSelection?.modelId)
        assertEquals("high", d.modelSelection?.effort)
        assertEquals("plan", d.modelSelection?.mode)
        assertEquals("msg-9", d.replyToMessageId)
        assertEquals("obx-7", d.editingOutboxEntryId)
        assertEquals(11L, d.editSessionId)

        val hostsById = mapOf(
            "env-mac" to HostConnectionSummary(
                id = "env-mac",
                name = "MacBook Pro",
                routeKind = ConnectionRouteKind.DIRECT_LAN,
                endpointSummary = "lan",
                isActive = true,
                isOnline = true,
            ),
        )
        val projectedPending = LiveGoatCoreClientProjections.projectPendingThreadDrafts(
            drafts = drafts,
            hostsById = hostsById,
        )
        assertEquals(1, projectedPending.size)
        assertEquals("env-mac::thr-42", projectedPending.single().key)
        assertEquals("Ship RS-2 wire-up tonight", projectedPending.single().title)
        assertEquals("MacBook Pro", projectedPending.single().environmentLabel)

        surfaces.refreshComposerDrafts(hostsById = hostsById)
        assertTrue("pendingThreadDrafts must remain same StateFlow instance", earlyFlow === surfaces.pendingThreadDrafts)
        assertEquals(1, earlyFlow.value.size)

        // P1-1: discardPendingDraft clears draft in Rust handle, flushes, and updates pendingThreadDrafts
        assertEquals(CoreActionResult.Accepted, surfaces.discardPendingDraft("env-mac::thr-42"))
        assertEquals(listOf(FakeDraftKey("env-mac", "thr-42")), fakeComposer.clearedKeys)
        assertTrue("Rust drafts must be empty after discard", surfaces.listComposerDrafts().isEmpty())
        assertTrue("pendingThreadDrafts must reflect discard", earlyFlow.value.isEmpty())
        assertEquals(1, fakeComposer.flushCalls)

        // Sticky model selection round-trip + clear
        assertNull(surfaces.getStickyModelSelection())
        val setRes = surfaces.setStickyModelSelection(
            ComposerSelection(
                modelId = "gpt-6.3-astra",
                modelLabel = "GPT-6.3 Astra",
                providerInstanceId = "openai",
                mode = "steer",
                effort = "max",
            ),
        )
        assertEquals(CoreActionResult.Accepted, setRes)
        assertEquals(1, fakeComposer.setStickyCalls)

        val loadedSticky = surfaces.getStickyModelSelection()
        assertNotNull(loadedSticky)
        assertEquals("openai", loadedSticky!!.providerInstanceId)
        assertEquals("gpt-6.3-astra", loadedSticky.modelId)
        assertEquals("max", loadedSticky.effort)
        assertEquals("steer", loadedSticky.mode)

        assertEquals(CoreActionResult.Accepted, surfaces.setStickyModelSelection(null))
        assertNull(surfaces.getStickyModelSelection())

        // Flush drafts
        assertEquals(CoreActionResult.Accepted, surfaces.flushComposerDrafts())
        assertEquals(2, fakeComposer.flushCalls)
    }

    @Test
    fun conversationCacheThreadBaselineLruRoundTripsCanonicalAndLegacyKeys() = runTest {
        assertEquals(
            "env-mac:thr-1",
            LiveGoatCoreClientProjections.threadBaselineScopeKey("env-mac", "thr-1"),
        )
        assertEquals(
            """["env-mac","thr-1"]""",
            LiveGoatCoreClientProjections.legacyThreadBaselineScopeKey("env-mac", "thr-1"),
        )

        val fakeCache = FakeRustConversationCache()
        val surfaces = LiveGoatCoreClientSurfaces()
        surfaces.attachRustConversationCacheForTest(fakeCache)

        val pageJson = JSONObject()
            .put(
                "lines",
                JSONArray().put(
                    JSONObject()
                        .put("seq", 12)
                        .put("type", "message")
                        .put("role", "assistant")
                        .put("text", "Baseline from Rust ConversationCache"),
                ),
            )
            .put("hasMore", false)
            .toString()

        val savedGen = surfaces.saveThreadBaselineJson(
            environmentId = "env-mac",
            threadId = "thr-1",
            seq = 12L,
            rawPageJson = pageJson,
            essential = true,
        )
        assertEquals(3L, savedGen)
        assertEquals(listOf("ESSENTIAL"), fakeCache.savedWriteClasses)
        // P3-1: negative seq must be rejected cleanly
        assertNull(surfaces.saveThreadBaseline("env-mac", "thr-1", -1L, byteArrayOf(1, 2)))

        val baseline = surfaces.loadThreadBaseline("env-mac", "thr-1", required = true)
        assertNotNull(baseline)
        assertEquals("env-mac:thr-1", baseline!!.scope)
        assertEquals(12L, baseline.baselineSeq)
        assertEquals(12L, baseline.cursorSeq)
        assertArrayEquals(pageJson.toByteArray(Charsets.UTF_8), baseline.baseline)
        assertEquals(listOf("REQUIRED"), fakeCache.loadedReadClasses)
        val baseline2 = surfaces.loadThreadBaseline("env-mac", "thr-1", required = true)
        assertEquals(baseline, baseline2)
        assertEquals(baseline.hashCode(), baseline2.hashCode())

        val parsed = surfaces.loadThreadBaselinePage("env-mac", "thr-1", required = false)
        assertNotNull(parsed)
        assertEquals(12L, parsed!!.maxSeq)
        assertEquals("Baseline from Rust ConversationCache", parsed.items.single().body)

        // Legacy RN key fallback (handled by Rust ConversationCache::load_thread_baseline)
        val legacyKey = LiveGoatCoreClientProjections.legacyThreadBaselineScopeKey("env-legacy", "thr-9")
        fakeCache.scopes[legacyKey] = FakeCachedScope(
            scope = legacyKey,
            baselineSeq = 4L,
            baseline = pageJson.toByteArray(Charsets.UTF_8),
            cursorSeq = 4L,
            generation = 2L,
        )
        val legacyHit = surfaces.loadThreadBaseline("env-legacy", "thr-9")
        assertNotNull(legacyHit)
        assertEquals(4L, legacyHit!!.baselineSeq)
    }

    // -------------------------------------------------------------------------
    // Deliverable 2: Durable NotesStoreHandle outbox, conflict & revocation + TF5-D alignment
    // -------------------------------------------------------------------------

    @Test
    fun notesStoreHandleBacksOutboxConflictRevocationAndControllerLifecycle() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val fakeNotes = FakeRustNotesStoreHandle(openedFromShellCache = true)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        val surfacesField = LiveGoatCoreClient::class.java.getDeclaredField("surfaces").apply { isAccessible = true }
        val surfaces = surfacesField.get(client) as LiveGoatCoreClientSurfaces
        surfaces.notes.attachRustNotesStoreForTest(
            backend = fakeNotes,
            onShellReopen = {
                fakeNotes.resetInFlightOnShellReopen()
                fakeNotes
            },
        )

        val controller = NotesOutboxRegistry.controllerFor(client)

        // 1. Enqueue -> Rust enqueueNoteOutbox
        val base1 = controller.enqueue(
            NoteEdit("env-1", "roadmap.md", "# Draft 1", NoteStatus.IDEA, "rev-1", 100L),
        )
        assertEquals("rev-1", base1)
        assertTrue(fakeNotes.callLog.any { it.startsWith("enqueueNoteOutbox:env-1:roadmap.md") })

        // 2. Transient retry clears in-flight via shell reopen and recovers on next flush
        controller.flush(
            environmentId = "env-1",
            send = { NoteDelivery.Retry(si.goat.mobile.features.notes.NotesText.Raw("offline")) },
            canSend = { true },
        )
        assertTrue(fakeNotes.callLog.any { it == "markNoteOutboxInFlight:env-1:roadmap.md" })
        assertTrue(fakeNotes.callLog.any { it == "reopenWithShellCache" })
        assertEquals(1, controller.getSnapshot().size)
        assertNull(controller.getSnapshot().single().inFlight)

        // 3. Conflict persists remote NoteDocumentItem JSON in Rust and survives reload
        val hubDoc = NoteDocumentItem(
            path = "roadmap.md",
            folder = null,
            title = "Hub Roadmap",
            status = NoteStatus.DOING,
            pinned = true,
            preview = "Remote change",
            revision = "rev-hub-2",
            updatedAt = "2026-12-20T12:00:00Z",
            size = 13,
            body = "Remote change",
        )
        controller.flush(
            environmentId = "env-1",
            send = { NoteDelivery.Conflict(hubDoc) },
            canSend = { true },
        )
        assertTrue(fakeNotes.callLog.any { it == "markNoteOutboxConflict:env-1:roadmap.md" })
        val reloaded = (client.loadNoteOutbox() as CoreValueResult.Success).value.single()
        assertEquals(NoteOutboxState.CONFLICT, reloaded.state)
        assertEquals("rev-hub-2", reloaded.current?.revision)
        assertEquals("Remote change", reloaded.current?.body)
        assertEquals(true, reloaded.current?.pinned)

        // 4. Resolve MINE rebases in Rust -> flush delivers -> ack removes from Rust
        controller.resolve("env-1", "roadmap.md", NoteConflictChoice.MINE)
        assertTrue(fakeNotes.callLog.any { it == "resolveNoteOutboxConflict:env-1:roadmap.md:true" })
        val rebased = controller.getSnapshot().single()
        assertEquals(NoteOutboxState.PENDING, rebased.state)
        assertEquals("rev-hub-2", rebased.baseRevision)

        controller.flush(
            environmentId = "env-1",
            send = { req ->
                assertEquals("rev-hub-2", req.baseRevision)
                NoteDelivery.Saved(hubDoc.copy(body = req.body, revision = "rev-3"))
            },
            canSend = { true },
        )
        assertTrue(fakeNotes.callLog.any { it.startsWith("ackNoteOutbox:env-1:roadmap.md:") && it.endsWith(":rev-3") })
        assertTrue(controller.getSnapshot().isEmpty())
        assertTrue((client.loadNoteOutbox() as CoreValueResult.Success).value.isEmpty())

        // 5. Revoke environment wipes outbox & blocks future enqueues; reinstate lifts active block
        controller.enqueue(NoteEdit("env-1", "secret.md", "Draft", NoteStatus.IDEA, null, 200L))
        assertEquals(1, controller.getSnapshot().size)

        val tombstone = controller.revokeEnvironment("env-1", NoteRevocationReason.WS_4401, 500L)
        assertTrue(tombstone.active)
        assertEquals(500L, tombstone.revokedAtMs)
        assertTrue(controller.isEnvironmentRevoked("env-1"))
        assertTrue(controller.getSnapshot().isEmpty())

        val rejected = runCatching {
            controller.enqueue(NoteEdit("env-1", "blocked.md", "Nope", NoteStatus.IDEA, null, 600L))
        }
        assertTrue("Revoked environment must reject enqueue", rejected.isFailure)

        val reinstated = controller.reinstateEnvironment("env-1")
        assertNotNull(reinstated)
        assertFalse(reinstated!!.active)
        assertFalse(controller.isEnvironmentRevoked("env-1"))

        // Enqueue at timestamp > revokedAtMs succeeds after reinstate
        controller.enqueue(NoteEdit("env-1", "after.md", "Fresh", NoteStatus.DOING, null, 700L))
        assertEquals(1, controller.getSnapshot().size)
        assertTrue(controller.discard("env-1", "after.md", version = 700L))
        assertTrue(fakeNotes.callLog.any { it == "removeNoteOutbox:env-1:after.md" })
        assertTrue(controller.getSnapshot().isEmpty())
        // 6. Newer edit arriving while in-flight survives ack with rebased revision; resolve THEIRS removes entry
        controller.enqueue(NoteEdit("env-1", "live.md", "v1", NoteStatus.IDEA, "rev-10", 800L))
        val sentSeq = mutableListOf<Pair<String, String?>>()
        var injectedNewer = false
        controller.flush(
            environmentId = "env-1",
            send = { req ->
                sentSeq.add(req.body to req.baseRevision)
                if (!injectedNewer) {
                    injectedNewer = true
                    controller.enqueue(NoteEdit("env-1", "live.md", "v2", NoteStatus.DOING, "rev-10", 810L))
                }
                NoteDelivery.Saved(hubDoc.copy(path = "live.md", body = req.body, revision = "rev-11"))
            },
            canSend = { true },
        )
        assertEquals(listOf("v1" to "rev-10", "v2" to "rev-11"), sentSeq)
        assertTrue(controller.getSnapshot().isEmpty())

        // Resolve THEIRS deletes conflicted row in Rust; double-tap resolve is idempotent (P2-1)
        controller.enqueue(NoteEdit("env-1", "conflict2.md", "mine", NoteStatus.IDEA, "rev-a", 900L))
        controller.flush("env-1", { NoteDelivery.Conflict(hubDoc.copy(path = "conflict2.md", revision = "rev-b")) }, { true })
        controller.resolve("env-1", "conflict2.md", NoteConflictChoice.THEIRS)
        controller.resolve("env-1", "conflict2.md", NoteConflictChoice.THEIRS)
        assertTrue(fakeNotes.callLog.any { it == "resolveNoteOutboxConflict:env-1:conflict2.md:false" })
        assertTrue(controller.getSnapshot().isEmpty())

        // P1-5: Editing a conflicted row via compatibility saveNoteOutboxRow persists new body/status
        val conflictDoc = hubDoc.copy(path = "compat-conflict.md", revision = "rev-remote")
        assertTrue(
            client.saveNoteOutboxRow(
                NoteOutboxRow("env-1", "compat-conflict.md", "v1", NoteStatus.IDEA, "rev-0", 920L, NoteOutboxState.CONFLICT, conflictDoc),
            ) is CoreValueResult.Success,
        )
        assertTrue(
            client.saveNoteOutboxRow(
                NoteOutboxRow("env-1", "compat-conflict.md", "v2 edited in conflict", NoteStatus.DOING, "rev-0", 925L, NoteOutboxState.CONFLICT, conflictDoc),
            ) is CoreValueResult.Success,
        )
        val editedConflict = (client.listNoteOutboxRows("env-1") as CoreValueResult.Success).value
            .first { it.path == "compat-conflict.md" }
        assertEquals(NoteOutboxState.CONFLICT, editedConflict.state)
        assertEquals("v2 edited in conflict", editedConflict.body)
        assertEquals(NoteStatus.DOING, editedConflict.status)
        assertEquals("rev-remote", editedConflict.current?.revision)
        assertTrue(client.removeNoteOutboxRow("env-1", "compat-conflict.md") is CoreValueResult.Success)

        // Compatibility saveNoteOutboxRow routes into Rust NotesStoreHandle too
        val compatRow = NoteOutboxRow("env-1", "compat.md", "Compat body", NoteStatus.DOING, "rev-c", 950L)
        assertTrue(client.saveNoteOutboxRow(compatRow) is CoreValueResult.Success)
        assertTrue(fakeNotes.callLog.any { it == "enqueueNoteOutbox:env-1:compat.md" })
        assertTrue(client.removeNoteOutboxRow("env-1", "compat.md") is CoreValueResult.Success)
        assertTrue(fakeNotes.callLog.any { it == "removeNoteOutbox:env-1:compat.md" })
    }

    @Test
    fun clearInFlightPreservesConcurrentEnvironmentsAndTitleTagsAndTransientOpenRetries() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val fakeNotes = FakeRustNotesStoreHandle(openedFromShellCache = true)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        val surfacesField = LiveGoatCoreClient::class.java.getDeclaredField("surfaces").apply { isAccessible = true }
        val surfaces = surfacesField.get(client) as LiveGoatCoreClientSurfaces

        // P1-4: Transient openWithShellCache failure must NOT latch or downgrade to in-memory
        var openAttempts = 0
        surfaces.notes.attachRustNotesStoreForTest(
            backend = null,
            onShellOpen = {
                openAttempts += 1
                if (openAttempts == 1) throw IllegalStateException("CacheShellError::Suspended")
                fakeNotes
            },
            onShellReopen = {
                fakeNotes.resetInFlightOnShellReopen()
                fakeNotes
            },
        )
        val firstAttempt = client.loadNoteOutbox()
        assertTrue("Transient shell open failure must surface Failure", firstAttempt is CoreValueResult.Failure)
        val secondAttempt = client.loadNoteOutbox()
        assertTrue("Subsequent call after foreground resume must retry openWithShellCache", secondAttempt is CoreValueResult.Success)
        assertEquals(2, openAttempts)

        // P1-3 + P2-2: Concurrent in-flight in env-1 & env-2; clearing env-1 must NOT reopen globally
        // or clobber env-2's in_flight_sent_ts, and must preserve env-1's title & tags!
        assertTrue(
            client.enqueueNoteOutboxRow("env-1", "a.md", "body1", NoteStatus.IDEA, "r1", 100L, title = "Alpha", tags = listOf("work")) is CoreValueResult.Success,
        )
        assertTrue(
            client.enqueueNoteOutboxRow("env-2", "b.md", "body2", NoteStatus.DOING, "r2", 200L, title = "Beta", tags = listOf("sync")) is CoreValueResult.Success,
        )
        assertTrue(client.markNoteOutboxInFlight("env-1", "a.md") is CoreValueResult.Success)
        assertTrue(client.markNoteOutboxInFlight("env-2", "b.md") is CoreValueResult.Success)

        val reopensBefore = fakeNotes.callLog.count { it == "reopenWithShellCache" }
        assertTrue(client.clearNoteOutboxInFlight("env-1", "a.md") is CoreValueResult.Success)
        assertEquals(
            "Must NOT reopen shell cache globally while env-2 is concurrently in-flight",
            reopensBefore,
            fakeNotes.callLog.count { it == "reopenWithShellCache" },
        )
        val env1Raw = fakeNotes.rawEntriesForTest("env-1").single()
        assertFalse(env1Raw.inFlight)
        assertEquals("Alpha", env1Raw.title)
        assertEquals(listOf("work"), env1Raw.tags)

        // env-2's in-flight state & sent timestamp must remain intact so ackNoteOutbox deletes it!
        val env2Ack = client.ackNoteOutboxRow("env-2", "b.md", 200L, "r2-saved")
        assertTrue(env2Ack is CoreValueResult.Success)
        assertNull("env-2 ack must succeed and remove entry", (env2Ack as CoreValueResult.Success).value)
        assertTrue(fakeNotes.listNoteOutbox("env-2").isEmpty())
    }

    @Test
    fun liveNotesHostCallsHasNoManualDiskOutboxAndPreservesTf5DWorkspaceWriteFile() = runTest {
        // Verify manual Kotlin disk outboxFile field/constructor parameter is deleted!
        val outboxFileFields = LiveNotesHostCalls::class.java.declaredFields.filter {
            it.type == java.io.File::class.java || it.name.contains("outboxFile", ignoreCase = true)
        }
        assertTrue("Superseded manual outboxFile disk cache must be deleted", outboxFileFields.isEmpty())

        // Verify TF5-D workspace_write_file contract remains intact
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "workspace_write_file" -> true to JSONObject()
                    .put(
                        "workspaceFileWritten",
                        JSONObject()
                            .put("relativePath", ".goat/notes/spec.md")
                            .put("version", "rev-99"),
                    )
                    .toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-1",
                socketId = "sock-1",
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", "env-1")
                .put("label", "Hub")
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "projects")
                .put(
                    "projects",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "p1")
                            .put("title", "goat")
                            .put("workspaceRoot", "/repo/goat"),
                    ),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "card_changed")
                .put("card", JSONObject().put("id", "thr-1").put("title", "Notes").put("cwd", "/repo/goat"))
                .toString(),
        )

        val outcome = client.writeNote("env-1", NoteWriteRequest("spec.md", "Hello", NoteStatus.DOING, "rev-98"))
        assertTrue(outcome is CoreValueResult.Success)
        val saved = (outcome as CoreValueResult.Success).value as NoteWriteOutcome.Saved
        assertEquals("rev-99", saved.note.revision)
        val writeParams = JSONObject(bridge.sentRpcs.last { it.method == "workspace_write_file" }.paramsJson)
        assertEquals("/repo/goat", writeParams.getString("cwd"))
        assertEquals("thr-1", writeParams.getString("threadId"))
        assertEquals(".goat/notes/spec.md", writeParams.getString("relativePath"))
        assertEquals("rev-98", writeParams.getString("expectedVersion"))
    }
}
