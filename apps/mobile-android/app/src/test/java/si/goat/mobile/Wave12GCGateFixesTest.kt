package si.goat.mobile

import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayInputStream
import java.io.File
import java.nio.file.Files
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.*
import si.goat.mobile.features.cloudprojects.*
import si.goat.mobile.features.reviewdecisions.*
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * Pure-JVM verification tests for Wave 12G C-gate review fixes:
 * 1. Live Decisions inbox live stream updates (arriving, resolved elsewhere, drafts/Skip/in-flight preserved).
 * 2. Production review attachment cleanup without a NoOp default (owned cache/files only; user originals kept).
 * 4. Nullable RemovedProjectDraftCleaner A9 hook without a NoOp object.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GCGateFixesTest {
    private val samplePatch = "@@ -1,2 +1,3 @@ fun main()\n line one\n-old two\n+new two\n+new three"

    @Before fun setUpMain() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun tearDownMain() = Dispatchers.resetMain()

    // --- Fix 1: Live Decisions live stream ---

    @Test
    fun fix1_unboundObserveLiveDecisionInboxEmitsNotAttachedOnce() = runTest {
        val unbound = UnboundGoatCoreClient()
        val first = unbound.observeLiveDecisionInbox().first()
        assertTrue("Expected Failure, got $first", first is CoreValueResult.Failure)
        val failure = first as CoreValueResult.Failure
        assertTrue(failure.isUnavailable)
        assertEquals(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, failure.message)

        val vm = LiveDecisionsViewModel(CoreReviewDecisionsRepository(unbound))
        assertFalse(vm.uiState.value.loading)
        assertEquals(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, vm.uiState.value.loadError)
    }

    @Test
    fun fix1_previewStreamUpdatesOpenViewModelOnArrivalAndExternalResolutionWithoutRefresh() = runTest {
        val previewReview = PreviewWave12GReview()
        val vm = LiveDecisionsViewModel(CoreReviewDecisionsRepository(previewReview))

        assertFalse(vm.uiState.value.loading)
        val initial = vm.uiState.value.items
        assertEquals(1, initial.size)
        val original = initial.single()

        val arriving = LiveDecisionItem(
            "live-approval-2", "env-studio", "Mac Studio", "thr-live-2", "Deploy staging",
            LiveDecisionKind.APPROVAL, "Approve deploy", requestId = "req-2",
            approvalOptions = listOf(LiveApprovalOption("accept", "Allow once")),
        )
        previewReview.updateLiveDecisionInbox(LiveDecisionInboxSnapshot(items = listOf(original, arriving)))
        assertEquals(listOf(original.id, arriving.id), vm.uiState.value.items.map { it.id })

        // Resolving elsewhere updates the open VM without calling refresh().
        previewReview.answerLiveDecision(original.environmentId, original.record?.id ?: original.id, "yes")
        assertEquals(listOf(arriving.id), vm.uiState.value.items.map { it.id })
        assertEquals(arriving.id, vm.uiState.value.current?.id)
    }

    @Test
    fun fix1_inFlightResponseTypedDraftAndSkipSurviveSnapshotChanges() = runTest {
        val approval = LiveDecisionItem(
            "item-approval", "env-1", "Mac Studio", "thr-1", "Deploy", LiveDecisionKind.APPROVAL,
            "Run deploy", requestId = "req-app", approvalOptions = listOf(LiveApprovalOption("accept", "Allow once")),
        )
        val question = LiveDecisionItem(
            "item-question", "env-1", "Mac Studio", "thr-2", "Config", LiveDecisionKind.USER_INPUT, "Region",
            requestId = "req-q",
            userInputQuestions = listOf(LiveUserInputQuestion("q1", "Which region?", listOf(LiveUserInputOption("us", "US")))),
        )
        val arriving = LiveDecisionItem(
            "item-arrived", "env-1", "Mac Studio", "thr-3", "Follow-up", LiveDecisionKind.APPROVAL,
            "Allow check", requestId = "req-3",
        )
        val stream = MutableStateFlow(Result.success(LiveDecisionInboxSnapshot(items = listOf(question, approval))))
        val approvalGate = CompletableDeferred<Result<Unit>>()
        val repo = object : LiveDecisionInboxRepository {
            override fun observeLiveDecisionInbox(): Flow<Result<LiveDecisionInboxSnapshot>> = stream
            override suspend fun loadLiveDecisionInbox() = stream.value
            override suspend fun answerLiveDecision(environmentId: String, decisionId: String, answer: String) = Result.success(Unit)
            override suspend fun respondLiveApproval(environmentId: String, threadId: String, requestId: String, decision: String) =
                approvalGate.await()
            override suspend fun submitLiveUserInput(environmentId: String, threadId: String, requestId: String, answers: Map<String, String>) =
                Result.success(Unit)
        }

        val vm = LiveDecisionsViewModel(repo)
        // Type a draft on question and Skip it so approval becomes current.
        vm.updateUserInputCustomAnswer(question.id, "q1", "eu-west-1")
        vm.skip()
        assertEquals(approval.id, vm.uiState.value.current?.id)
        assertEquals(listOf(question.id), vm.uiState.value.skippedIds)

        // Start an in-flight approval response.
        vm.respondCurrentApproval("accept")
        assertTrue(vm.uiState.value.busyById[approval.id] == true)
        assertTrue(vm.uiState.value.responding)

        // While approval is in flight, a new item arrives at the front of the snapshot.
        stream.value = Result.success(LiveDecisionInboxSnapshot(items = listOf(arriving, question, approval)))

        // In-flight response, selected item, typed draft, and Skip order all survive the snapshot change.
        assertEquals(approval.id, vm.uiState.value.current?.id)
        assertTrue(vm.uiState.value.busyById[approval.id] == true)
        assertTrue(vm.uiState.value.responding)
        assertEquals("eu-west-1", vm.uiState.value.userInputDrafts(question)["q1"]?.customAnswer)
        assertEquals(listOf(question.id), vm.uiState.value.skippedIds)

        // Now approval is resolved elsewhere on the stream while our call is still pending.
        stream.value = Result.success(LiveDecisionInboxSnapshot(items = listOf(arriving, question)))
        assertNull(vm.uiState.value.busyById[approval.id])
        assertEquals(arriving.id, vm.uiState.value.current?.id)
        assertEquals("eu-west-1", vm.uiState.value.userInputDrafts(question)["q1"]?.customAnswer)

        // Completing the stale in-flight call with a failure must not write an error back.
        approvalGate.complete(Result.failure(IllegalStateException("Already closed")))
        assertNull(vm.uiState.value.errorsById[approval.id])
    }

    // --- Fix 2: Production review attachment cleanup ---

    @Test
    fun fix2_reviewAttachmentReleaserHasNoNoOpDefault() {
        val hasNoOpCompanion = ReviewCommentAttachmentReleaser::class.java.declaredClasses
            .any { nested -> nested.declaredMethods.any { it.name == "getNoOp" } }
        assertFalse(
            "ReviewCommentAttachmentReleaser.NoOp must be removed (no empty defaults)",
            hasNoOpCompanion,
        )
    }

    @Test
    fun fix2_productionReleaserCleansOwnedFilesOnDismissRemovalAndRejectionAndKeepsComposerTransfersAndUserOriginals() {
        val sandbox = Files.createTempDirectory("wave12g-attachments-test").toFile()
        try {
            val cacheDir = File(sandbox, "cache").apply { mkdirs() }
            val filesDir = File(sandbox, "files").apply { mkdirs() }
            val userOriginalsDir = File(sandbox, "user-photos").apply { mkdirs() }
            val releaser = AppOwnedReviewAttachmentReleaser(listOf(cacheDir, filesDir))
            val vm = ReviewAndDecisionsViewModel(
                repository = PreviewReviewDecisionsRepository(),
                attachmentReleaser = releaser,
            )
            vm.loadReview("git:working-tree", "Working tree", listOf(ReviewDiffParser.parseFilePatch("f1", "App.kt", samplePatch)))

            fun ownedFile(dir: File, name: String): Pair<File, ReviewCommentImageAttachment> {
                val file = File(dir, name).apply { writeBytes(byteArrayOf(1, 2, 3, 4)) }
                val uri = file.toURI().toString()
                return file to ReviewCommentImageAttachment(name, name, "image/png", file.length(), uri, uri)
            }

            // 1. Single removal releases only the removed owned file.
            vm.tapLine("App.kt", 2)
            val (keepFile, keepAtt) = ownedFile(cacheDir, "keep.png")
            val (removeFile, removeAtt) = ownedFile(filesDir, "remove.png")
            vm.addPickedCommentImages(listOf(keepAtt, removeAtt))
            vm.removeCommentAttachment(removeAtt.id)
            assertFalse("Removed owned file must be deleted", removeFile.exists())
            assertTrue("Other attached file must remain", keepFile.exists())

            // 2. Dismissal releases remaining owned files.
            vm.dismissComposer()
            assertFalse("Dismissal must delete remaining owned file", keepFile.exists())

            // 3. Rejection over the 100-attachment limit releases rejected owned files while keeping accepted ones.
            vm.tapLine("App.kt", 2)
            val acceptedEntries = (1..REVIEW_COMMENT_MAX_ATTACHMENTS).map { i ->
                ownedFile(cacheDir, "ok-$i.png")
            }
            val (overflowFile, overflowAtt) = ownedFile(cacheDir, "overflow.png")
            vm.addPickedCommentImages(acceptedEntries.map { it.second } + overflowAtt)
            assertFalse("Over-limit rejected owned file must be deleted", overflowFile.exists())
            assertTrue("Accepted owned files must stay", acceptedEntries.all { it.first.exists() })

            // 4. Transfer to composer keeps transferred files on disk.
            vm.updateComment("Look at this line")
            vm.submitComment()
            assertEquals(REVIEW_COMMENT_MAX_ATTACHMENTS, vm.uiState.value.composer.attachments.size)
            assertTrue("Transferred composer attachments must remain on disk", acceptedEntries.all { it.first.exists() })

            // 5. User originals outside cache/files, traversal URIs, escaping symlinks, and content:// are never deleted.
            val userOriginal = File(userOriginalsDir, "camera-orig.jpg").apply { writeBytes(byteArrayOf(9, 8, 7)) }
            val escapingLink = File(cacheDir, "escape-link.jpg")
            Files.createSymbolicLink(escapingLink.toPath(), userOriginal.toPath())
            val traversalUri = "file://${cacheDir.absolutePath}/../user-photos/camera-orig.jpg"
            releaser.release(
                listOf(
                    ReviewCommentImageAttachment("u1", "camera-orig.jpg", "image/jpeg", 3L, userOriginal.toURI().toString()),
                    ReviewCommentImageAttachment("u2", "traversal.jpg", "image/jpeg", 3L, traversalUri),
                    ReviewCommentImageAttachment("u3", "escape.jpg", "image/jpeg", 3L, escapingLink.toURI().toString()),
                    ReviewCommentImageAttachment("u4", "picker.jpg", "image/jpeg", 3L, "content://media/picker/0/42"),
                ),
            )
            assertTrue("User original must NEVER be deleted", userOriginal.exists())
        } finally {
            sandbox.deleteRecursively()
        }
    }

    // --- Fix 4: Nullable RemovedProjectDraftCleaner A9 hook ---

    @Test
    fun fix4_removedProjectDraftCleanerHasNoNoOpObjectAndSkipsSafelyWhenNull() {
        val hasNoOpCompanion = RemovedProjectDraftCleaner::class.java.declaredClasses
            .any { nested -> nested.declaredMethods.any { it.name == "getNoOp" } }
        assertFalse(
            "RemovedProjectDraftCleaner.NoOp must be removed; use nullable RemovedProjectDraftCleaner?",
            hasNoOpCompanion,
        )

        // Registration and ViewModel accept null draftCleaner and skip cleanup cleanly during removal.
        val registry = GoatDestinationRegistry().apply {
            registerCloudProjectsDestinations(PreviewGoatCoreClient(), draftCleaner = null)
        }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsProjectOverview))

        val vmNullCleaner = CloudAndProjectsViewModel(PreviewCloudProjectsRepository(), draftCleaner = null)
        vmNullCleaner.loadProjects()
        vmNullCleaner.requestRemoval("group-goat")
        vmNullCleaner.confirmRemoval()
        assertTrue(vmNullCleaner.uiState.value.projects.isEmpty())
        assertNull(vmNullCleaner.uiState.value.alert)

        // Coordinator still invokes a provided fake cleaner and ignores cleaner errors without aborting removal.
        val cleared = mutableListOf<Pair<String, String>>()
        val m1 = ProjectCheckout("p1", "goat-a", "env-1", "Studio", "/src/a")
        val m2 = ProjectCheckout("p2", "goat-b", "env-2", "Mini", "/src/b")
        val remaining = mutableListOf(m1, m2)
        val repo = object : CloudProjectsRepository by PreviewCloudProjectsRepository() {
            override suspend fun projects() = Result.success(
                if (remaining.isEmpty()) emptyList() else listOf(ProjectGroup("g1", "goat", remaining.toList())),
            )
            override suspend fun projectThreads(groupId: String, members: Set<CheckoutKey>) =
                Result.success(emptyList<ProjectThreadRef>() to 0)
            override suspend fun deleteProject(environmentId: String, projectId: String, force: Boolean): Result<Unit> {
                remaining.removeAll { it.environmentId == environmentId && it.projectId == projectId }
                return Result.success(Unit)
            }
        }
        val fakeCleaner = RemovedProjectDraftCleaner { envId, projectId ->
            cleared += envId to projectId
            if (projectId == "p1") error("draft store unavailable")
        }
        val vmWithCleaner = CloudAndProjectsViewModel(repo, draftCleaner = fakeCleaner)
        vmWithCleaner.loadProjects()
        vmWithCleaner.requestRemoval("g1")
        vmWithCleaner.confirmRemoval()
        assertEquals(listOf("env-1" to "p1", "env-2" to "p2"), cleared)
        assertTrue(vmWithCleaner.uiState.value.projects.isEmpty())
        assertNull(vmWithCleaner.uiState.value.alert)
    }

    // --- Fix 5: Review attachment staging failure, unsupported MIME, and cancellation cleanup ---

    @Test
    fun fix5_policyRejectsUnsupportedImageMimeTypesAndUnstagedBlankUriOnPickerAndPaste() {
        val heic = ReviewCommentImageAttachment("heic-1", "photo.heic", "image/heic", 1024L, "file:///cache/photo.heic")
        val svg = ReviewCommentImageAttachment("svg-1", "icon.svg", "image/svg+xml", 512L, "file:///cache/icon.svg")
        val unstaged = ReviewCommentImageAttachment("u-1", "shot.png", "image/png", 512L, "", "")

        val pickedUnsupported = ReviewCommentAttachmentPolicy.validatePickedImages(listOf(heic, svg), existingCount = 0)
        assertTrue("Unsupported image/* MIMEs must not pass picker validation", pickedUnsupported.accepted.isEmpty())
        assertEquals(listOf("heic-1", "svg-1"), pickedUnsupported.rejected.map { it.id })
        assertEquals("Unsupported file type for 'icon.svg'.", pickedUnsupported.error)

        val pastedUnsupported = ReviewCommentAttachmentPolicy.validatePastedImages(listOf(heic), existingCount = 0)
        assertTrue("Unsupported image/* MIME must not pass paste validation", pastedUnsupported.accepted.isEmpty())
        assertEquals(listOf("heic-1"), pastedUnsupported.rejected.map { it.id })
        assertEquals("Could not read a pasted image.", pastedUnsupported.error)

        val pickedBlank = ReviewCommentAttachmentPolicy.validatePickedImages(listOf(unstaged), existingCount = 0)
        assertTrue("Blank unstaged URI must be rejected on picker", pickedBlank.accepted.isEmpty())
        assertEquals("Failed to read 'shot.png'.", pickedBlank.error)

        val pastedBlank = ReviewCommentAttachmentPolicy.validatePastedImages(listOf(unstaged), existingCount = 0)
        assertTrue("Blank unstaged URI must be rejected on paste", pastedBlank.accepted.isEmpty())
        assertEquals("Could not read a pasted image.", pastedBlank.error)
    }
}

/**
 * Robolectric Compose UI & Android storage tests for Wave 12G C-gate review fixes (uses real
 * Android Main looper via `Dispatchers.resetMain()` so Compose's global dispatcher stays clean).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
class Wave12GCGateFixesUiTest {
    @Before fun useAndroidMain() = Dispatchers.resetMain()

    @Test
    fun fix1_liveDecisionsScreenUpdatesWhenStreamChangesWithoutRefresh() {
        val previewReview = PreviewWave12GReview()
        val vm = LiveDecisionsViewModel(CoreReviewDecisionsRepository(previewReview))
        val arriving = LiveDecisionItem(
            "live-item-new", "env-studio", "Mac Studio", "thr-live", "Arrived live thread",
            LiveDecisionKind.APPROVAL, "Approve live build", requestId = "req-live",
        )
        mounted({
            LiveDecisionsScreen(vm, onBack = {}, onOpenDecisionHistory = null, onOpenThread = null)
        }) {
            assertTrue("Ship the release?" in allTexts())
            previewReview.updateLiveDecisionInbox(LiveDecisionInboxSnapshot(items = listOf(arriving)))
            assertTrue("Approve live build" in allTexts())
            assertFalse("Ship the release?" in allTexts())
        }
    }

    @Test
    fun fix2_stagingCopiesIntoAppCacheAndReleasingLeavesSourceOriginalIntact() = runTest {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val sourceDir = Files.createTempDirectory("wave12g-user-source").toFile()
        try {
            val userSource = File(sourceDir, "original.png").apply { writeBytes(byteArrayOf(10, 20, 30, 40)) }
            val stagedUri = ReviewCommentAttachmentStorage.stageUriToCache(
                context = context,
                sourceUri = Uri.fromFile(userSource),
                attachmentId = "att-stage-1",
                displayName = "original.png",
                dispatcher = UnconfinedTestDispatcher(),
            )
            assertNotNull("Expected staged cache URI", stagedUri)
            val stagedFile = File(java.net.URI(stagedUri!!).path)
            assertTrue("Staged file should exist inside app cache", stagedFile.exists())
            assertTrue(stagedFile.canonicalPath.startsWith(context.cacheDir.canonicalPath))

            AppOwnedReviewAttachmentReleaser(context).release(
                listOf(ReviewCommentImageAttachment("att-stage-1", "original.png", "image/png", 4L, stagedUri)),
            )
            assertFalse("Staged app-owned copy must be deleted", stagedFile.exists())
            assertTrue("User source original must stay untouched", userSource.exists())
        } finally {
            sourceDir.deleteRecursively()
        }
    }

    @Test
    fun fix5_stagingFailureOnPickerAndPasteRejectsWithRnErrorAndNeverReachesComposer() = runTest {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val sourceDir = Files.createTempDirectory("wave12g-stage-fail").toFile()
        try {
            val pngFile = File(sourceDir, "shot.png").apply {
                val bmp = Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888)
                outputStream().use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }
                bmp.recycle()
            }
            val uri = Uri.fromFile(pngFile)
            val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository(), attachmentReleaser = AppOwnedReviewAttachmentReleaser(context))
            val patch = "@@ -1,2 +1,3 @@ fun main()\n line one\n-old two\n+new two\n+new three"
            vm.loadReview("git:working-tree", "Working tree", listOf(ReviewDiffParser.parseFilePatch("f1", "App.kt", patch)))
            vm.tapLine("App.kt", 2)

            val failingStage: suspend (Context, Uri, String, String, String, Long, CoroutineDispatcher, (String) -> Unit) -> ReviewCommentStagingResult =
                { _, _, _, _, _, _, _, _ -> ReviewCommentStagingResult.Failed }
            ingestReviewCommentUris(
                context, listOf(uri), isPaste = false, releaser = AppOwnedReviewAttachmentReleaser(context),
                onDeliver = vm::addPickedCommentImages, dispatcher = UnconfinedTestDispatcher(testScheduler), stageOriginal = failingStage,
            )
            assertTrue("Failed picker staging must not add unstaged URI", vm.uiState.value.commentAttachments.isEmpty())
            assertEquals("Failed to read 'shot.png'.", vm.uiState.value.alert?.message)
            vm.dismissAlert()

            ingestReviewCommentUris(
                context, listOf(uri), isPaste = true, releaser = AppOwnedReviewAttachmentReleaser(context),
                onDeliver = vm::pasteCommentImages, dispatcher = UnconfinedTestDispatcher(testScheduler), stageOriginal = failingStage,
            )
            assertTrue("Failed paste staging must not add unstaged URI", vm.uiState.value.commentAttachments.isEmpty())
            assertEquals(REVIEW_COMMENT_PASTE_ALERT_TITLE, vm.uiState.value.alert?.title)
            assertEquals("Could not read a pasted image.", vm.uiState.value.alert?.message)

            vm.updateComment("No unstaged URI")
            vm.submitComment()
            assertTrue("Nothing failed may reach composer", vm.uiState.value.composer.attachments.isEmpty())
        } finally {
            sourceDir.deleteRecursively()
        }
    }

    @Test
    fun fix5_unsupportedMimeConvertedToJpegOrRejectedPerRn() = runTest {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val sourceDir = Files.createTempDirectory("wave12g-mime").toFile()
        try {
            val bmpFile = File(sourceDir, "photo.bmp").apply {
                val bmp = Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888)
                outputStream().use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }
                bmp.recycle()
            }
            val svgFile = File(sourceDir, "vector.svg").apply { writeText("<svg xmlns='http://www.w3.org/2000/svg'/>") }
            val releaser = AppOwnedReviewAttachmentReleaser(context)
            val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository(), attachmentReleaser = releaser)
            val dispatcher = UnconfinedTestDispatcher(testScheduler)

            // Decodable unsupported image/* converts to JPEG and stages into app cache (picker & paste).
            ingestReviewCommentUris(context, listOf(Uri.fromFile(bmpFile)), isPaste = false, releaser = releaser, onDeliver = vm::addPickedCommentImages, dispatcher = dispatcher)
            ingestReviewCommentUris(context, listOf(Uri.fromFile(bmpFile)), isPaste = true, releaser = releaser, onDeliver = vm::pasteCommentImages, dispatcher = dispatcher)
            val converted = vm.uiState.value.commentAttachments
            assertEquals(2, converted.size)
            assertEquals(listOf("photo.jpg", "pasted-image.jpeg"), converted.map { it.name })
            assertTrue(converted.all { it.mimeType == "image/jpeg" && it.fileUri.startsWith("file:") && File(java.net.URI(it.fileUri).path).canonicalPath.startsWith(context.cacheDir.canonicalPath) })
            assertNull(vm.uiState.value.alert)

            // Undecodable unsupported image/* is rejected per RN on picker and paste.
            ingestReviewCommentUris(context, listOf(Uri.fromFile(svgFile)), isPaste = false, releaser = releaser, onDeliver = vm::addPickedCommentImages, dispatcher = dispatcher)
            assertEquals(2, vm.uiState.value.commentAttachments.size)
            assertEquals("Unsupported file type for 'vector.svg'.", vm.uiState.value.alert?.message)
            vm.dismissAlert()

            ingestReviewCommentUris(context, listOf(Uri.fromFile(svgFile)), isPaste = true, releaser = releaser, onDeliver = vm::pasteCommentImages, dispatcher = dispatcher)
            assertEquals(2, vm.uiState.value.commentAttachments.size)
            assertEquals(REVIEW_COMMENT_PASTE_ALERT_TITLE, vm.uiState.value.alert?.title)
            assertEquals("Could not read a pasted image.", vm.uiState.value.alert?.message)
            vm.dismissComposer()
        } finally {
            sourceDir.deleteRecursively()
        }
    }

    @Test
    fun fix5_stagingCancellationAfterCopyDeletesStagedFile() = runTest {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val cacheFolder = File(context.cacheDir, REVIEW_COMMENT_ATTACHMENT_DIR).apply { deleteRecursively() }
        val payload = byteArrayOf(1, 2, 3, 4, 5, 6, 7, 8)
        val ioDispatcher = StandardTestDispatcher(testScheduler)

        // (a) Cancelled right after copy finishes (inside stream close, before withContext returns).
        val uriClose = Uri.parse("content://si.goat.mobile.test/cancel-after-copy.png")
        var jobA: Job? = null
        var sawCancelA = false
        shadowOf(context.contentResolver).registerInputStream(
            uriClose,
            object : ByteArrayInputStream(payload) {
                override fun close() { super.close(); jobA?.cancel() }
            },
        )
        jobA = launch {
            try { ReviewCommentAttachmentStorage.stageUriToCache(context, uriClose, "att-cancel-1", "cancel-after-copy.png", dispatcher = ioDispatcher) }
            catch (c: CancellationException) { sawCancelA = true; throw c }
        }
        testScheduler.advanceUntilIdle()
        jobA.join()
        assertTrue("CancellationException must propagate to caller", sawCancelA)
        assertTrue("Staged file must be deleted on post-copy cancel", cacheFolder.listFiles().orEmpty().isEmpty())

        // (b) Cancelled during dispatch handoff after withContext block already returned.
        val uriResume = Uri.parse("content://si.goat.mobile.test/cancel-on-resume.png")
        shadowOf(context.contentResolver).registerInputStream(uriResume, ByteArrayInputStream(payload))
        var jobB: Job? = null
        var sawCancelB = false
        var callerDispatches = 0
        val cancelOnResumeDispatcher = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                if (++callerDispatches >= 2) jobB?.cancel()
                ioDispatcher.dispatch(context, block)
            }
        }
        jobB = launch(cancelOnResumeDispatcher) {
            try { ReviewCommentAttachmentStorage.stageUriToCache(context, uriResume, "att-cancel-2", "cancel-on-resume.png", dispatcher = ioDispatcher) }
            catch (c: CancellationException) { sawCancelB = true; throw c }
        }
        testScheduler.advanceUntilIdle()
        jobB.join()
        assertTrue("CancellationException must propagate on resume cancel", sawCancelB)
        assertTrue("Staged file must be deleted on resume cancel", cacheFolder.listFiles().orEmpty().isEmpty())
    }

    @Test
    fun fix3_projectOverviewNotAttachedShowsErrorAndRetryNotChooseProjectEmptyState() {
        val viewModel = CloudAndProjectsViewModel(CoreCloudProjectsRepository(UnboundGoatCoreClient()))
        mounted({ ProjectsManagerScreen(viewModel) }) {
            val texts = allTexts()
            assertFalse(
                "Not-attached load failure must not render the choose-project empty state; got $texts",
                "Choose a project with the filter above to manage its name, checkouts and removal." in texts,
            )
            assertTrue(
                "Expected not-attached error message, got $texts",
                UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON in texts,
            )
            assertTrue("Expected Retry button on load failure, got $texts", "Retry" in texts)
        }
    }

    @Test
    fun fix3_projectOverviewFailureShowsSanitizedErrorAndRetryReloads() {
        var attempts = 0
        val sample = PreviewCloudProjectsRepository()
        val repo = object : CloudProjectsRepository by sample {
            override suspend fun projects(): Result<List<ProjectGroup>> {
                attempts += 1
                return when (attempts) {
                    1 -> Result.failure(IllegalStateException("TypeError: Cannot read properties of undefined"))
                    2 -> Result.failure(IllegalStateException("Host offline"))
                    else -> sample.projects()
                }
            }
        }
        val viewModel = CloudAndProjectsViewModel(repo)
        mounted({ ProjectsManagerScreen(viewModel) }) {
            assertEquals(1, attempts)
            val firstTexts = allTexts()
            assertTrue("Expected RN fallback error copy 'An error occurred.', got $firstTexts", "An error occurred." in firstTexts)
            assertTrue("Expected Retry control, got $firstTexts", "Retry" in firstTexts)

            clickByText("Retry")
            assertEquals(2, attempts)
            val secondTexts = allTexts()
            assertTrue("Expected clean host error 'Host offline', got $secondTexts", "Host offline" in secondTexts)

            clickByText("Retry")
            assertEquals(3, attempts)
            val recoveredTexts = allTexts()
            assertFalse("Error should clear after successful Retry, got $recoveredTexts", "Host offline" in recoveredTexts)
            assertTrue("Expected reloaded project name 'goat', got $recoveredTexts", "goat" in recoveredTexts)
        }
    }

    // --- Minimal Robolectric Compose harness matching Wave12GOverviewChromeTest ---

    private class MountedScope {
        fun idle() {
            val looper = shadowOf(Looper.getMainLooper())
            repeat(60) { if (!looper.isIdle) looper.runOneTask() }
        }
        fun nodes(): List<SemanticsNode> {
            idle()
            fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
            fun findRoots(view: View): List<RootForTest> = buildList {
                if (view is RootForTest) add(view)
                if (view is ViewGroup) for (i in 0 until view.childCount) addAll(findRoots(view.getChildAt(i)))
            }
            val global = Class.forName("android.view.WindowManagerGlobal")
            val instance = global.getMethod("getInstance").invoke(null)
            @Suppress("UNCHECKED_CAST")
            val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
            return views.flatMap(::findRoots).flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
        }
        fun allTexts(): List<String> = nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } }
        fun clickByText(label: String) {
            val target = nodes().lastOrNull { n ->
                n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } &&
                    n.config.getOrNull(SemanticsActions.OnClick) != null && SemanticsProperties.EditableText !in n.config
            } ?: nodes().lastOrNull { n ->
                n.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == label } &&
                    n.config.getOrNull(SemanticsActions.OnClick) != null
            }
            assertNotNull("Expected clickable node '$label', got texts=${allTexts()}", target)
            target!!.config[SemanticsActions.OnClick].action?.invoke()
            idle()
        }
    }

    private fun mounted(content: @Composable () -> Unit, verify: MountedScope.() -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent { GoatNativeTheme { content() } }
            MountedScope().apply { idle(); verify() }
        } finally {
            controller.pause().stop().destroy()
            MountedScope().idle()
        }
    }
}
