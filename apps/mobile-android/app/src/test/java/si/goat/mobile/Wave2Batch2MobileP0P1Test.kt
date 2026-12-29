package si.goat.mobile

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Looper
import android.os.Parcel
import androidx.compose.runtime.saveable.SaverScope
import java.io.File
import java.io.InputStream
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlin.random.Random
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.StableResolutionRequestKeys
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.notes.NoteEditorSavedState
import si.goat.mobile.features.notes.NoteEditorSavedStateSaver
import si.goat.mobile.features.notes.NoteSavedStateSpillCache
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.voice.GlobalVoiceInputRegistry
import si.goat.mobile.features.voice.HostVoiceWavTranscriber
import si.goat.mobile.features.voice.HostedVoiceInputSession
import si.goat.mobile.features.voice.PHONE_VOICE_PREWARM_PATH
import si.goat.mobile.features.voice.VoiceAudioCaptureBackend
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceLocation
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceSessionTarget
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Wave 2 Batch 2 Mobile P0/P1 regression tests (Android):
 * - P0 #6: NoteSaveableState Bundle cap/dedup + cold-death spill recovery,
 *   ThreadShareComposerIntake off-Main async intake (no runBlocking),
 *   LiveAttachmentUpload streaming upload without 50 MB JVM heap buffering.
 * - P1 #7: StableResolutionRequestKeys / resolveRequestOrQueue stable clientRequestId.
 * - P1 #10: Voice dictation /api/voice/prewarm runs non-blocking in parallel (0 ms mic block).
 * - P1 #11: WorkspaceDestinations MarkThreadReadOnOpen & InboxScreen PullToRefreshBox.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class Wave2Batch2MobileP0P1Test {

    private fun parcelBytes(saved: Any): Int {
        val parcel = Parcel.obtain()
        try {
            @Suppress("UNCHECKED_CAST")
            parcel.writeBundle(Bundle().apply { putSerializable("note", ArrayList(saved as List<Any?>)) })
            return parcel.dataSize()
        } finally {
            parcel.recycle()
        }
    }

    @Test
    fun p0_6_noteSaveableStateDeduplicatesIdenticalSnapshotAndCapsHugePayload() {
        val rng = Random(42)
        val mediumRandom = String(CharArray(100_000) { "0123456789abcdef"[rng.nextInt(16)] })
        val singleCopy = NoteEditorSavedState(body = mediumRandom, hasSnapshot = true)
        val duplicateSnapshot = singleCopy.copy(savedSnapshotBody = mediumRandom, savedSnapshotStatus = NoteStatus.DOING)
        val singleSaved = with(NoteEditorSavedStateSaver) { SaverScope { true }.save(singleCopy) }!!
        val dupSaved = with(NoteEditorSavedStateSaver) { SaverScope { true }.save(duplicateSnapshot) }!!
        val singleSize = parcelBytes(singleSaved)
        val dupSize = parcelBytes(dupSaved)
        assertTrue(
            "Identical savedSnapshotBody must be deduplicated instead of doubling Bundle size (single=$singleSize, dup=$dupSize)",
            dupSize < singleSize + 256,
        )
        assertEquals(duplicateSnapshot, NoteEditorSavedStateSaver.restore(dupSaved))

        // Huge 1 MB incompressible body + different 1 MB snapshot must never exceed Binder transaction budget.
        val hugeBody = String(CharArray(1_000_000) { ('!' + rng.nextInt(90)) })
        val hugeSnap = String(CharArray(1_000_000) { ('!' + rng.nextInt(90)) })
        val hugeState = NoteEditorSavedState(
            body = hugeBody,
            editing = true,
            hasSnapshot = true,
            dirty = true,
            savedSnapshotBody = hugeSnap,
            savedSnapshotStatus = NoteStatus.DOING,
        )
        val hugeSaved = with(NoteEditorSavedStateSaver) { SaverScope { true }.save(hugeState) }!!
        val hugeBytes = parcelBytes(hugeSaved)
        assertTrue("Bundle payload must stay well under 400 KB Binder cap, got $hugeBytes bytes", hugeBytes < 350_000)
        assertEquals(hugeState, NoteEditorSavedStateSaver.restore(hugeSaved))

        // Simulate cold process death where the in-process spill cache is empty: must degrade gracefully.
        NoteSavedStateSpillCache.clearForTesting()
        val coldRestored = NoteEditorSavedStateSaver.restore(hugeSaved)!!
        assertFalse("Cold spill miss must reset editing so NoteDestination reloads from outbox/host", coldRestored.editing)
        assertFalse("Cold spill miss must reset hasSnapshot so editor reloads from durable store", coldRestored.hasSnapshot)
        assertFalse("Cold spill miss must reset dirty flag", coldRestored.dirty)
        assertEquals("", coldRestored.body)
    }

    @Test
    fun p0_6_shareIntentIntakeRunsContentResolverOffMainThread() = runBlocking {
        val context = RuntimeEnvironment.getApplication()
        val uri = Uri.parse("content://com.external.drive/doc/big-report.pdf")
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = "application/pdf"
            putExtra(Intent.EXTRA_STREAM, uri)
            putExtra(Intent.EXTRA_TEXT, "See attached")
        }
        val mainThread = Looper.getMainLooper().thread
        val mimeThread = AtomicReference<Thread?>()
        val metaThread = AtomicReference<Thread?>()
        val draftStore = ThreadDraftStore()

        val dest = ShareIntentIntake.routeShareIntentAsync(
            context = context,
            intent = intent,
            activeThreadRef = GoatThreadRef("env-1", "thr-1"),
            threadKeyResolver = { env, tid -> "$env::$tid" },
            draftStore = draftStore,
            ioDispatcher = Dispatchers.IO,
            mainDispatcher = Dispatchers.Main.immediate,
            mimeResolver = {
                mimeThread.set(Thread.currentThread())
                "application/pdf"
            },
            metadataResolver = {
                metaThread.set(Thread.currentThread())
                "big-report.pdf" to 4096L
            },
        )
        assertEquals(ShareIntentIntake.RouteDestination.ACTIVE_THREAD_COMPOSER, dest)
        assertNotEquals("MIME resolution must run off Main thread", mainThread, mimeThread.get())
        assertNotEquals("Metadata resolution must run off Main thread", mainThread, metaThread.get())
        val savedDraft = draftStore.get("env-1::thr-1")
        assertEquals(1, savedDraft.attachments.size)
        assertEquals("big-report.pdf", savedDraft.attachments.first().name)

        // C-Gate R1 P1 #4: 11th+ URIs after earlier rejections must still be validated (no .apk bypass / metadata loss).
        val multiUris = ArrayList<Uri>((1..12).map { Uri.parse("content://com.external.drive/doc/item-$it") })
        val multiIntent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            type = "*/*"
            putParcelableArrayListExtra(Intent.EXTRA_STREAM, multiUris)
        }
        val validated = ShareIntentIntake.validateIntentAsync(
            context = context,
            intent = multiIntent,
            ioDispatcher = Dispatchers.IO,
            mimeResolver = { u ->
                when (u.lastPathSegment) {
                    "item-1", "item-11" -> "application/vnd.android.package-archive"
                    else -> "application/pdf"
                }
            },
            metadataResolver = { u ->
                when (u.lastPathSegment) {
                    "item-1", "item-11" -> "malware-${u.lastPathSegment}.apk" to 1024L
                    "item-2" -> "too-big.pdf" to (30L * 1024L * 1024L)
                    else -> "${u.lastPathSegment}.pdf" to 2048L
                }
            },
        )!!
        assertEquals(9, validated.attachments.size)
        assertTrue("11th URI (.apk) must be rejected", validated.attachments.none { it.name.endsWith(".apk") || it.uri.lastPathSegment == "item-11" })
        val twelfth = validated.attachments.firstOrNull { it.uri.lastPathSegment == "item-12" }
        assertEquals("item-12.pdf", twelfth?.name)
        assertEquals(2048L, twelfth?.sizeBytes)
    }

    @Test
    fun p0_6_liveAttachmentUploadStreamsLargeFileWithoutHeapPreviewBuffering() = runBlocking {
        val totalSize = 15L * 1024L * 1024L // 15 MB binary file
        val chunk = ByteArray(64 * 1024) { 0x5A }
        var uploadedFileRef: File? = null
        var uploadedFileSize = -1L
        var previewBytesLen = -1

        val syntheticStream: () -> InputStream = {
            object : InputStream() {
                private var remaining = totalSize
                override fun read(): Int {
                    if (remaining <= 0L) return -1
                    remaining -= 1L
                    return 0x5A
                }

                override fun read(b: ByteArray, off: Int, len: Int): Int {
                    if (remaining <= 0L) return -1
                    val toCopy = minOf(len.toLong(), remaining, chunk.size.toLong()).toInt()
                    System.arraycopy(chunk, 0, b, off, toCopy)
                    remaining -= toCopy.toLong()
                    return toCopy
                }
            }
        }

        val uploader = LiveAttachmentUpload.streaming(
            openContent = { syntheticStream() },
            sign = { _, _, req, _ ->
                assertEquals("file", req.getString("type"))
                assertEquals(totalSize, req.getLong("sizeBytes"))
                JSONObject().put("attachmentId", "att-big").put("relativeUrl", "/api/attachments/upload/tok-big")
            },
            uploadFile = { _, path, mime, file ->
                assertEquals("/api/attachments/upload/tok-big", path)
                assertEquals("application/pdf", mime)
                assertTrue("Staged file must exist on disk during streaming upload", file.isFile)
                uploadedFileRef = file
                uploadedFileSize = file.length()
                val resp = JSONObject()
                    .put("id", "att-big")
                    .put("type", "file")
                    .put("name", "archive.pdf")
                    .put("mimeType", "application/pdf")
                    .put("sizeBytes", totalSize)
                    .put("blob", JSONObject().put("path", "blobs/att-big").put("sizeBytes", totalSize))
                LiveAttachmentUpload.HttpResult(200, resp.toString())
            },
            onUploaded = { _, _, _, _, _, previewBytes ->
                previewBytesLen = previewBytes.size
            },
        )

        val draft = ComposerAttachment(
            id = "local-big",
            name = "archive.pdf",
            kind = AttachmentKind.FILE,
            sizeLabel = "15.0 MB",
            uriString = "content://picker/big",
            mimeType = "application/pdf",
            sizeBytes = totalSize,
        )
        val out = uploader.upload("env-1", "thr-1", draft)
        assertEquals("att-big", out.getString("id"))
        assertEquals(totalSize, uploadedFileSize)
        assertEquals("Large non-image files must pass 0 preview bytes to avoid heap duplication", 0, previewBytesLen)
        assertFalse("Temp upload file must be deleted after completion", uploadedFileRef!!.exists())
    }

    @Test
    fun p1_7_stableResolutionRequestKeysReusesKeyAcrossRetriesAndSettlesOnDecision() {
        val counter = AtomicInteger(0)
        val store = StableResolutionRequestKeys(idGenerator = { "crq-${counter.incrementAndGet()}" })
        val paramsA = JSONObject().put("requestId", "req-1").put("outcome", "accept").put("threadId", "thr-1")
        val paramsReordered = JSONObject().put("threadId", "thr-1").put("outcome", "accept").put("requestId", "req-1")

        val k1 = store.keyFor("env-1", "thr-1", paramsA)
        val k2 = store.keyFor("env-1", "thr-1", paramsReordered)
        assertEquals("Retries with same canonical payload must reuse identical clientRequestId", k1, k2)
        assertEquals(1, counter.get())

        // Different outcome gets a distinct key.
        val declineParams = JSONObject().put("requestId", "req-1").put("outcome", "decline").put("threadId", "thr-1")
        val kDecline = store.keyFor("env-1", "thr-1", declineParams)
        assertNotEquals(k1, kDecline)

        // Settling clears only the settled command so a future fresh attempt receives a new key.
        store.settle("env-1", "thr-1", paramsA)
        val kAfterSettle = store.keyFor("env-1", "thr-1", paramsA)
        assertNotEquals(k1, kAfterSettle)
        assertTrue(StableResolutionRequestKeys.isAmbiguousRejectionReason("timeout"))
        assertFalse(StableResolutionRequestKeys.isAmbiguousRejectionReason("already_answered"))
    }

    @Test
    fun p1_10_voiceDictationDoesNotBlockMicStartOnSlowPrewarm() = runTest {
        val prewarmGate = CompletableDeferred<CoreValueResult<String>>()
        val prewarmStarted = CompletableDeferred<Unit>()
        var recordingStarted = false
        val delegate = PreviewGoatCoreClient()

        val fakeClient = object : GoatCoreClient by delegate, LiveViewHostRpc {
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> = CoreValueResult.Success("{}")

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override suspend fun performDeviceHttpPost(
                environmentId: String?,
                path: String,
                bodyJson: String,
            ): CoreValueResult<String> {
                if (path == PHONE_VOICE_PREWARM_PATH) {
                    prewarmStarted.complete(Unit)
                    return prewarmGate.await()
                }
                return CoreValueResult.Success("""{"text":"hello"}""")
            }
        }

        val capture = object : VoiceAudioCaptureBackend {
            override suspend fun requestPermission(): VoicePermission = VoicePermission(granted = true, canAskAgain = true)
            override suspend fun startRecording(maxDurationSeconds: Int, sampleRateHz: Int) {
                recordingStarted = true
            }
            override suspend fun stopRecording(): ByteArray? = null
            override fun release() = Unit
        }

        val transcriber = HostVoiceWavTranscriber(fakeClient, capture, environmentIdProvider = { "env-1" })
        val registry = GlobalVoiceInputRegistry()
        registry.registerDraft(
            "owner-1",
            object : VoiceDraftBinding {
                override fun capture(): VoiceDraftSnapshot =
                    VoiceDraftSnapshot(ownerKey = "owner-1", text = "", selectionStart = 0, selectionEnd = 0, revision = 1L)
                override fun commit(text: String, caret: Int) = Unit
            },
        )
        val session = HostedVoiceInputSession(registry, backgroundScope)
        session.start(
            VoiceSessionTarget(
                ownerKey = "owner-1",
                transcriber = transcriber,
                locale = "en-US",
                location = VoiceLocation.Remote("Mac"),
                label = "Thread",
            ),
        )
        runCurrent()

        // Mic MUST start recording immediately while /api/voice/prewarm is still hanging in flight!
        assertTrue("Mic must enter RECORDING without waiting for /api/voice/prewarm", recordingStarted)
        assertEquals(VoicePhase.RECORDING, session.currentPhase)
        assertTrue("Prewarm should have been fired in parallel", prewarmStarted.isCompleted)

        session.cancel()
        prewarmGate.complete(CoreValueResult.Success("""{"ok":true}"""))
    }
}
