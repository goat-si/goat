package si.goat.mobile.features.composerattach

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.A8TestStringResolver
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.HOST_CALL_NOT_ATTACHED
import si.goat.mobile.features.threads.PreviewComposerAttachHostCalls
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.attach.ALERT_TITLE_ATTACH_FILE
import si.goat.mobile.features.threads.attach.ALERT_TITLE_ATTACH_MEDIA
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_ATTACHMENTS
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.CandidateAttachmentInput
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuActionId
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuConfig
import si.goat.mobile.features.threads.attach.ComposerCameraRefusal
import si.goat.mobile.features.threads.attach.ComposerMediaPickerPlan
import si.goat.mobile.features.threads.attach.attachmentFailureDialog
import si.goat.mobile.features.threads.attach.buildComposerAttachmentMenuItems
import si.goat.mobile.features.threads.attach.cameraRefusalDialog
import si.goat.mobile.features.threads.attach.clampFileAttachmentUploadBytes
import si.goat.mobile.features.threads.attach.fileAttachmentTooLargeMessage
import si.goat.mobile.features.threads.attach.formatComposerAttachmentSize
import si.goat.mobile.features.threads.attach.resolveComposerMediaPickerPlan
import si.goat.mobile.features.threads.attach.validateCapturedPhotoCandidate
import si.goat.mobile.features.threads.attach.validatePickedFileCandidates
import si.goat.mobile.features.threads.attach.validatePickedMediaCandidates

internal fun ComposerAttachText.resolveEnglish(): String = when (this) {
    is ComposerAttachText.Res -> {
        if (args.isEmpty()) {
            A8TestStringResolver.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is ComposerAttachText -> arg.resolveEnglish()
                    else -> arg
                }
            }
            A8TestStringResolver.getString(id, *resolvedArgs)
        }
    }
    is ComposerAttachText.Raw -> text
    is ComposerAttachText.Joined -> parts.joinToString(separator) { it.resolveEnglish() }
}

class ComposerAttachLogicTest {

    @Test
    fun menuRowsMatchRnOrderAndCopyWhenAllCapabilitiesPresent() {
        val items = buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = true,
                isDraft = false,
                canOpenMediaStudio = true,
                persistence = ThreadPersistenceState(supported = true, enabled = true, disabled = false),
            ),
        )

        assertEquals(
            listOf(
                ComposerAttachmentMenuActionId.PHOTOS,
                ComposerAttachmentMenuActionId.CAMERA,
                ComposerAttachmentMenuActionId.FILES,
                ComposerAttachmentMenuActionId.MEDIA_STUDIO,
                ComposerAttachmentMenuActionId.PERSISTENCE,
            ),
            items.map { it.id },
        )
        assertEquals("Photo Library", items[0].title.resolveEnglish())
        assertEquals("Take Photo", items[1].title.resolveEnglish())
        assertEquals("Choose Files", items[2].title.resolveEnglish())
        assertEquals("Media Studio", items[3].title.resolveEnglish())
        assertEquals("Persistence mode", items[4].title.resolveEnglish())
        assertEquals(
            "Keeps working on longer tasks in this thread. May use more time and tokens.",
            items[4].subtitle?.resolveEnglish(),
        )
        assertEquals(true, items[4].checked)
        assertTrue(items[4].enabled)
    }

    @Test
    fun menuHidesMediaStudioInDraftOrWhenRouteUnregistered() {
        val draftItems = buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = true,
                isDraft = true,
                canOpenMediaStudio = true,
                persistence = null,
            ),
        )
        assertEquals(
            listOf(
                ComposerAttachmentMenuActionId.PHOTOS,
                ComposerAttachmentMenuActionId.CAMERA,
                ComposerAttachmentMenuActionId.FILES,
            ),
            draftItems.map { it.id },
        )

        val unregisteredItems = buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = false,
                isDraft = false,
                canOpenMediaStudio = false,
                persistence = null,
            ),
        )
        assertEquals(
            listOf(
                ComposerAttachmentMenuActionId.PHOTOS,
                ComposerAttachmentMenuActionId.CAMERA,
            ),
            unregisteredItems.map { it.id },
        )
    }

    @Test
    fun menuHidesChooseFilesAndPersistenceWhenUnsupportedOrUnattached() {
        val items = buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = false,
                isDraft = false,
                canOpenMediaStudio = true,
                persistence = ThreadPersistenceState(supported = false, enabled = false),
            ),
        )
        assertEquals(
            listOf(
                ComposerAttachmentMenuActionId.PHOTOS,
                ComposerAttachmentMenuActionId.CAMERA,
                ComposerAttachmentMenuActionId.MEDIA_STUDIO,
            ),
            items.map { it.id },
        )

        val disabledPersistence = buildComposerAttachmentMenuItems(
            ComposerAttachmentMenuConfig(
                supportsFiles = true,
                isDraft = false,
                canOpenMediaStudio = true,
                persistence = ThreadPersistenceState(supported = true, enabled = false, disabled = true),
            ),
        ).last()
        assertEquals(ComposerAttachmentMenuActionId.PERSISTENCE, disabledPersistence.id)
        assertEquals(false, disabledPersistence.checked)
        assertFalse(disabledPersistence.enabled)
    }

    @Test
    fun mediaPickerPlanMatchesRemainingSlotsAndVideoSupport() {
        assertEquals(
            ComposerMediaPickerPlan.LimitReached,
            resolveComposerMediaPickerPlan(existingCount = COMPOSER_MAX_ATTACHMENTS, maxVideoBytes = 50_000_000L),
        )
        assertEquals(
            ComposerMediaPickerPlan.Single(includeVideo = false),
            resolveComposerMediaPickerPlan(existingCount = COMPOSER_MAX_ATTACHMENTS - 1, maxVideoBytes = null),
        )
        assertEquals(
            ComposerMediaPickerPlan.Single(includeVideo = true),
            resolveComposerMediaPickerPlan(existingCount = COMPOSER_MAX_ATTACHMENTS - 1, maxVideoBytes = 20_000_000L),
        )
        assertEquals(
            ComposerMediaPickerPlan.Multiple(maxItems = 5, includeVideo = true),
            resolveComposerMediaPickerPlan(existingCount = COMPOSER_MAX_ATTACHMENTS - 5, maxVideoBytes = 20_000_000L),
        )
        assertEquals(
            ComposerMediaPickerPlan.Multiple(maxItems = 50, includeVideo = false),
            resolveComposerMediaPickerPlan(
                existingCount = 0,
                maxVideoBytes = null,
                platformMaxItems = 50,
            ),
        )
    }

    @Test
    fun fileSizeFormattingAndClampingMatchRnClientRuntime() {
        assertEquals(COMPOSER_MAX_FILE_BYTES, clampFileAttachmentUploadBytes(COMPOSER_MAX_FILE_BYTES * 2))
        assertEquals(12L * 1024L * 1024L, clampFileAttachmentUploadBytes(12L * 1024L * 1024L))

        assertEquals(
            "'report.pdf' exceeds the 50 MB attachment limit.",
            fileAttachmentTooLargeMessage("report.pdf", COMPOSER_MAX_FILE_BYTES).resolveEnglish(),
        )
        assertEquals(
            "'photo.png' exceeds the 10 MB attachment limit.",
            fileAttachmentTooLargeMessage("photo.png", COMPOSER_MAX_IMAGE_BYTES).resolveEnglish(),
        )
        assertEquals(
            "'tiny.txt' exceeds the 512 KB attachment limit.",
            fileAttachmentTooLargeMessage("tiny.txt", 512L * 1024L).resolveEnglish(),
        )
        assertEquals(
            "'one.bin' exceeds the 1 byte attachment limit.",
            fileAttachmentTooLargeMessage("one.bin", 1L).resolveEnglish(),
        )
        assertEquals("0 bytes", formatComposerAttachmentSize(0L))
        assertEquals("1 KB", formatComposerAttachmentSize(10L))
        assertEquals("1.0 MB", formatComposerAttachmentSize(1024L * 1024L))
    }

    @Test
    fun validatePickedMediaEnforcesImageCapVideoAvailabilityAndRemainingSlots() {
        val atCap = validatePickedMediaCandidates(
            existingCount = COMPOSER_MAX_ATTACHMENTS,
            maxVideoBytes = COMPOSER_MAX_FILE_BYTES,
            candidates = emptyList(),
        )
        assertTrue(atCap.accepted.isEmpty())
        assertEquals("You can attach up to 100 attachments per message.", atCap.error?.resolveEnglish())

        val overImageLimit = validatePickedMediaCandidates(
            existingCount = 0,
            maxVideoBytes = null,
            candidates = listOf(
                CandidateAttachmentInput(
                    id = "img-1",
                    name = "huge.jpg",
                    uriString = "content://media/1",
                    mimeType = "image/jpeg",
                    sizeBytes = COMPOSER_MAX_IMAGE_BYTES + 1L,
                    isImage = true,
                ),
            ),
        )
        assertTrue(overImageLimit.accepted.isEmpty())
        assertEquals("'huge.jpg' exceeds the 10 MB attachment limit.", overImageLimit.error?.resolveEnglish())

        val videoWithoutSupport = validatePickedMediaCandidates(
            existingCount = 0,
            maxVideoBytes = null,
            candidates = listOf(
                CandidateAttachmentInput(
                    id = "vid-1",
                    name = "clip.mp4",
                    uriString = "content://media/2",
                    mimeType = "video/mp4",
                    sizeBytes = 2L * 1024L * 1024L,
                    isVideo = true,
                ),
            ),
        )
        assertTrue(videoWithoutSupport.accepted.isEmpty())
        assertEquals("Video attachments are unavailable here.", videoWithoutSupport.error?.resolveEnglish())

        val overflow = validatePickedMediaCandidates(
            existingCount = COMPOSER_MAX_ATTACHMENTS - 1,
            maxVideoBytes = COMPOSER_MAX_FILE_BYTES,
            candidates = listOf(
                CandidateAttachmentInput(
                    id = "img-ok",
                    name = "first.png",
                    uriString = "content://media/3",
                    mimeType = "image/png",
                    sizeBytes = 2048L,
                    isImage = true,
                ),
                CandidateAttachmentInput(
                    id = "img-extra",
                    name = "second.png",
                    uriString = "content://media/4",
                    mimeType = "image/png",
                    sizeBytes = 2048L,
                    isImage = true,
                ),
            ),
        )
        assertEquals(1, overflow.accepted.size)
        assertEquals(AttachmentKind.IMAGE, overflow.accepted.first().kind)
        assertEquals("content://media/3", overflow.accepted.first().uriString)
        assertEquals("image/png", overflow.accepted.first().mimeType)
        assertEquals(2048L, overflow.accepted.first().sizeBytes)
        assertEquals("You can attach up to 100 attachments per message.", overflow.error?.resolveEnglish())
    }

    @Test
    fun validatePickedFilesEnforcesServerCapabilityLimitEmptyAndOverflow() {
        val unsupported = validatePickedFileCandidates(
            existingCount = 0,
            maxFileBytes = null,
            candidates = emptyList(),
        )
        assertTrue(unsupported.accepted.isEmpty())
        assertEquals("This server does not support file attachments.", unsupported.error?.resolveEnglish())

        val emptyAndLarge = validatePickedFileCandidates(
            existingCount = 0,
            maxFileBytes = 5L * 1024L * 1024L,
            candidates = listOf(
                CandidateAttachmentInput(
                    id = "f-empty",
                    name = "blank.txt",
                    uriString = "content://docs/1",
                    mimeType = "text/plain",
                    sizeBytes = 0L,
                ),
                CandidateAttachmentInput(
                    id = "f-valid",
                    name = "design.pdf",
                    uriString = "content://docs/2",
                    mimeType = "application/pdf",
                    sizeBytes = 250_000L,
                ),
                CandidateAttachmentInput(
                    id = "f-big",
                    name = "archive.zip",
                    uriString = "content://docs/3",
                    mimeType = "application/zip",
                    sizeBytes = 6L * 1024L * 1024L,
                ),
            ),
        )
        assertEquals(1, emptyAndLarge.accepted.size)
        assertEquals("design.pdf", emptyAndLarge.accepted.first().name)
        assertEquals(AttachmentKind.FILE, emptyAndLarge.accepted.first().kind)
        assertEquals("'archive.zip' exceeds the 5 MB attachment limit.", emptyAndLarge.error?.resolveEnglish())

        val imageFilePromoted = validatePickedFileCandidates(
            existingCount = 0,
            maxFileBytes = 50L * 1024L * 1024L,
            candidates = listOf(
                CandidateAttachmentInput(
                    id = "f-img",
                    name = "mock.png",
                    uriString = "content://docs/4",
                    mimeType = "image/png",
                    sizeBytes = 512_000L,
                ),
            ),
        )
        assertEquals(AttachmentKind.IMAGE, imageFilePromoted.accepted.single().kind)
        assertNull(imageFilePromoted.error)
    }

    @Test
    fun cameraRefusalAndFailureDialogsMatchRnVerbatim() {
        val denied = cameraRefusalDialog(ComposerCameraRefusal.PERMISSION_DENIED)
        assertEquals("Camera access needed", denied.title.resolveEnglish())
        assertEquals("Camera access was denied for this app. Open Settings to enable it.", denied.message.resolveEnglish())
        assertEquals("Open Settings", denied.primaryActionLabel.resolveEnglish())
        assertEquals("Cancel", denied.secondaryActionLabel?.resolveEnglish())
        assertTrue(denied.opensAppSettings)

        val dismissed = cameraRefusalDialog(ComposerCameraRefusal.PERMISSION_DISMISSED)
        assertEquals("Camera access needed", dismissed.title.resolveEnglish())
        assertEquals("Camera access is off. Tap Take Photo again to allow it.", dismissed.message.resolveEnglish())
        assertEquals("OK", dismissed.primaryActionLabel.resolveEnglish())
        assertFalse(dismissed.opensAppSettings)

        val unavailable = cameraRefusalDialog(ComposerCameraRefusal.CAMERA_UNAVAILABLE)
        assertEquals("Camera unavailable", unavailable.title.resolveEnglish())
        assertEquals(
            "This device has no camera to take a photo with. Choose one from your Photo Library instead.",
            unavailable.message.resolveEnglish(),
        )

        val combined = attachmentFailureDialog(
            title = ALERT_TITLE_ATTACH_MEDIA,
            error = ComposerAttachText.Raw("'big.jpg' exceeds the 10 MB attachment limit."),
            rejectedCount = 2,
        )
        assertNotNull(combined)
        assertEquals("Could not attach photo or video", combined!!.title.resolveEnglish())
        assertEquals(
            "'big.jpg' exceeds the 10 MB attachment limit.\n\nYou can attach up to 100 attachments per message.",
            combined.message.resolveEnglish(),
        )
        assertNull(attachmentFailureDialog(ALERT_TITLE_ATTACH_FILE, error = null, rejectedCount = 0))
    }

    @Test
    fun hostCallsDefaultToNotAttachedAndPreviewReturnsDemoData() = runTest {
        val unattached = object : ComposerAttachHostCalls {}
        val capFailure = unattached.getComposerFileAttachmentCapability("env-1")
        assertTrue(capFailure is CoreValueResult.Failure && capFailure.isUnavailable && capFailure.message == HOST_CALL_NOT_ATTACHED)
        val persistFailure = unattached.getThreadPersistenceState("t-1")
        assertTrue(persistFailure is CoreValueResult.Failure && persistFailure.isUnavailable)
        val toggleFailure = unattached.setThreadPersistenceEnabled("t-1", true)
        assertTrue(toggleFailure is CoreValueResult.Failure && toggleFailure.isUnavailable)

        val preview = PreviewComposerAttachHostCalls()
        val cap = preview.getComposerFileAttachmentCapability("host-mac-lan") as CoreValueResult.Success
        assertTrue(cap.value.supported)
        assertEquals(COMPOSER_MAX_FILE_BYTES, cap.value.maxUploadBytes)

        val initial = preview.getThreadPersistenceState("thread-m3b") as CoreValueResult.Success
        assertTrue(initial.value.supported)
        assertFalse(initial.value.enabled)

        val toggled = preview.setThreadPersistenceEnabled("thread-m3b", true) as CoreValueResult.Success
        assertTrue(toggled.value.enabled)
        val reread = preview.getThreadPersistenceState("thread-m3b") as CoreValueResult.Success
        assertTrue(reread.value.enabled)
    }

    @Test
    fun validateCapturedPhotoHandlesCapUnreadableOversizedAndSuccess() {
        val atCap = validateCapturedPhotoCandidate(existingCount = COMPOSER_MAX_ATTACHMENTS, candidate = null)
        assertTrue(atCap.accepted.isEmpty())
        assertEquals("You can attach up to 100 attachments per message.", atCap.error?.resolveEnglish())

        val cancelled = validateCapturedPhotoCandidate(existingCount = 0, candidate = null)
        assertTrue(cancelled.accepted.isEmpty())
        assertNull(cancelled.error)

        val unreadable = validateCapturedPhotoCandidate(
            existingCount = 0,
            candidate = CandidateAttachmentInput(
                id = "c-1",
                name = "shot.jpg",
                uriString = "content://media/1",
                mimeType = "image/jpeg",
                sizeBytes = 0L,
                isImage = true,
                unreadable = true,
            ),
        )
        assertEquals("Failed to read 'shot.jpg'.", unreadable.error?.resolveEnglish())

        val tooLarge = validateCapturedPhotoCandidate(
            existingCount = 0,
            candidate = CandidateAttachmentInput(
                id = "c-2",
                name = "raw.jpg",
                uriString = "content://media/2",
                mimeType = "image/jpeg",
                sizeBytes = COMPOSER_MAX_IMAGE_BYTES + 10L,
                isImage = true,
            ),
        )
        assertEquals("'raw.jpg' exceeds the 10 MB attachment limit.", tooLarge.error?.resolveEnglish())

        val ok = validateCapturedPhotoCandidate(
            existingCount = 0,
            candidate = CandidateAttachmentInput(
                id = "c-3",
                name = "camera.jpg",
                uriString = "content://media/3",
                mimeType = "image/jpeg",
                sizeBytes = 512_000L,
                isImage = true,
            ),
        )
        assertNull(ok.error)
        assertEquals(1, ok.accepted.size)
        assertEquals(AttachmentKind.IMAGE, ok.accepted.single().kind)
        assertEquals("content://media/3", ok.accepted.single().uriString)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun threadViewModelAddAttachmentsPersistsMetadataAndEnforcesCap() =
        runTest(UnconfinedTestDispatcher()) {
            val unboundVm = ThreadViewModel(
                threadId = "nonexistent",
                coreClient = UnboundGoatCoreClient(),
                scope = backgroundScope,
            )
            assertEquals(
                0,
                unboundVm.addAttachments(
                    listOf(
                        ComposerAttachment(
                            id = "u-1",
                            name = "x.png",
                            kind = AttachmentKind.IMAGE,
                            sizeLabel = "10 KB",
                            uriString = "content://x",
                            mimeType = "image/png",
                            sizeBytes = 10_240L,
                        ),
                    ),
                ),
            )
            assertTrue(unboundVm.uiState.value.attachments.isEmpty())

            val vm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = PreviewGoatCoreClient(),
                scope = backgroundScope,
            )
            val batch = (1..102).map { index ->
                ComposerAttachment(
                    id = "att-$index",
                    name = "file-$index.txt",
                    kind = AttachmentKind.FILE,
                    sizeLabel = "2 KB",
                    uriString = "content://docs/$index",
                    mimeType = "text/plain",
                    sizeBytes = 2048L,
                )
            }
            val rejected = vm.addAttachments(batch)
            assertEquals(2, rejected)
            assertEquals(COMPOSER_MAX_ATTACHMENTS, vm.uiState.value.attachments.size)
            assertEquals("content://docs/1", vm.uiState.value.attachments.first().uriString)
            assertEquals("text/plain", vm.uiState.value.attachments.first().mimeType)
            assertEquals(2048L, vm.uiState.value.attachments.first().sizeBytes)

            vm.removeAttachment("att-1")
            assertEquals(COMPOSER_MAX_ATTACHMENTS - 1, vm.uiState.value.attachments.size)
        }
}
