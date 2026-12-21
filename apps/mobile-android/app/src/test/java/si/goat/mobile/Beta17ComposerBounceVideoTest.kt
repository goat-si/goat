package si.goat.mobile

import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import java.io.File
import java.nio.file.Files
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.LiveGoatRichContentHost
import si.goat.mobile.designsystem.components.ComposerTextFieldSynchronizer
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotExternalClearTracker
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.buildGoatBotComposerRenderSlice
import si.goat.mobile.features.bots.chat.resolveGoatBotDraftAttachmentCandidate
import si.goat.mobile.features.bots.chat.resolveGoatBotMediaPickerType
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.collectMarkdownImages
import si.goat.mobile.features.richcontent.media.InlineVideoController
import si.goat.mobile.features.richcontent.media.InlineVideoPhase
import si.goat.mobile.features.richcontent.media.MarkdownParagraphSegment
import si.goat.mobile.features.richcontent.media.isAllowedMarkdownVideoHref
import si.goat.mobile.features.richcontent.media.isDirectRemoteVideoUrl
import si.goat.mobile.features.richcontent.media.isMarkdownVideoSource
import si.goat.mobile.features.richcontent.media.splitMarkdownParagraphMedia
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.threads.attach.CandidateAttachmentInput
import si.goat.mobile.features.threads.attach.inferVideoMimeType
import si.goat.mobile.features.threads.attach.isComposerVideoAttachment
import si.goat.mobile.features.threads.attach.validatePickedMediaCandidates
import si.goat.mobile.features.threads.detail.ThreadComposerExternalRevisionTracker
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.buildThreadComposerRenderSlice

/**
 * Beta .17 P0/P1 red-first verification suite:
 * - Part A (P0): Composer typing / Hangul IME / selection / focus stability during rapid tool calls.
 * - Part B (P1): Inline Markdown videos (`![...](clip.mp4)`, `<video>`, standalone video links),
 *   direct & host-loaded video playback, fullscreen support, and video attachment pickers/MIME/thumbnails
 *   across Thread Detail, New Task, and Bot Chat.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17ComposerBounceVideoTest {

    // ---- Part A (P0): Composer Typing / Hangul IME / Focus Stability ----

    @Test
    fun composerSyncPreservesHangulImeCompositionAndSelectionAcrossRapidToolCalls() {
        val sync = ComposerTextFieldSynchronizer(initialText = "", initialExternalRevision = 0L)

        // User starts composing Korean Hangul: "ㅎ" -> "하" -> "한" -> "한글" with active composition range.
        val step1 = TextFieldValue(text = "ㅎ", selection = TextRange(1), composition = TextRange(0, 1))
        assertEquals("ㅎ", sync.onLocalChange(step1))

        // Rapid tool-call recomposition arrives with stale external text "" before ViewModel emits "ㅎ".
        repeat(20) {
            sync.reconcileExternal(externalText = "", externalRevision = 0L)
            assertEquals("Stale external empty text must not clear composing Hangul", "ㅎ", sync.value.text)
            assertEquals(TextRange(0, 1), sync.value.composition)
            assertEquals(TextRange(1), sync.value.selection)
        }

        val step2 = TextFieldValue(text = "한글", selection = TextRange(2), composition = TextRange(1, 2))
        assertEquals("한글", sync.onLocalChange(step2))

        // Delayed echo of earlier keystroke "ㅎ" arrives alongside a tool call -> must NOT roll back "한글"!
        sync.reconcileExternal(externalText = "ㅎ", externalRevision = 0L)
        assertEquals("Delayed earlier keystroke echo must not roll back newer text", "한글", sync.value.text)
        assertEquals(TextRange(1, 2), sync.value.composition)
        assertEquals(TextRange(2), sync.value.selection)

        // ViewModel catches up with "한글" -> preserves active composition & mid-string cursor selection.
        sync.reconcileExternal(externalText = "한글", externalRevision = 0L)
        assertEquals("한글", sync.value.text)
        assertEquals(TextRange(1, 2), sync.value.composition)
        assertEquals(TextRange(2), sync.value.selection)

        // User moves cursor to middle (index 1) and another 30 tool calls arrive -> selection preserved!
        val midCursor = TextFieldValue(text = "한글", selection = TextRange(1), composition = null)
        assertNull("Selection-only edit must not re-emit text", sync.onLocalChange(midCursor))
        repeat(30) {
            sync.reconcileExternal(externalText = "한글", externalRevision = 0L)
            assertEquals(TextRange(1), sync.value.selection)
        }
    }

    @Test
    fun composerSyncDoesNotBounceOnBackspaceWhileOlderEchoesAreInFlight() {
        val sync = ComposerTextFieldSynchronizer(initialText = "", initialExternalRevision = 0L)
        assertEquals("a", sync.onLocalChange(TextFieldValue("a", TextRange(1))))
        assertEquals("ab", sync.onLocalChange(TextFieldValue("ab", TextRange(2))))
        assertEquals("a", sync.onLocalChange(TextFieldValue("a", TextRange(1))))

        // Stale "ab" arrives while local text is already backspaced to "a" -> must stay "a".
        sync.reconcileExternal(externalText = "ab", externalRevision = 0L)
        assertEquals("a", sync.value.text)
        assertEquals(TextRange(1), sync.value.selection)

        // Final "a" arrives -> stays "a".
        sync.reconcileExternal(externalText = "a", externalRevision = 0L)
        assertEquals("a", sync.value.text)
    }

    @Test
    fun composerSyncAppliesGenuineExternalMutationsAndRevisionBumps() {
        val sync = ComposerTextFieldSynchronizer(initialText = "hello", initialExternalRevision = 0L)

        // External Send clears draft to "".
        sync.reconcileExternal(externalText = "", externalRevision = 0L)
        assertEquals("", sync.value.text)
        assertEquals(TextRange(0), sync.value.selection)
        assertNull(sync.value.composition)

        // User types "@file" and popover replaces it externally with "@file:App.kt ".
        assertEquals("@file", sync.onLocalChange(TextFieldValue("@file", TextRange(5))))
        sync.reconcileExternal(externalText = "@file", externalRevision = 0L)
        sync.reconcileExternal(externalText = "@file:App.kt ", externalRevision = 0L)
        assertEquals("@file:App.kt ", sync.value.text)
        assertEquals(TextRange("@file:App.kt ".length), sync.value.selection)

        // Fast-send edge case: user types "x", taps Send before "x" echoes, and Send bumps externalRevision with "".
        val fastSync = ComposerTextFieldSynchronizer(initialText = "", initialExternalRevision = 0L)
        assertEquals("x", fastSync.onLocalChange(TextFieldValue("x", TextRange(1))))
        fastSync.reconcileExternal(externalText = "", externalRevision = 1L)
        assertEquals("", fastSync.value.text)
        assertEquals(TextRange(0), fastSync.value.selection)
    }

    @Test
    fun threadComposerRenderSliceIsInvariantAcrossIncomingToolCallFeedMutations() {
        val base = ThreadUiState(
            threadId = "env-1::thr-1",
            hasSnapshot = true,
            isStreaming = true,
            draftText = "작업중",
        )
        val sliceBefore = buildThreadComposerRenderSlice(
            state = base,
            sendAllowed = true,
            sendBlockedReason = null,
            placeholderOverride = null,
            hasPendingApproval = false,
            dictationActive = false,
        )

        val toolItem = ThreadFeedItem(
            id = "tool-1",
            kind = ThreadMessageKind.TOOL,
            authorLabel = "Tool",
            body = "Running gradle test",
            timestampLabel = "01:02",
            toolCall = ToolCallPayload(
                toolName = "run_command",
                commandOrPath = "./gradlew test",
                summary = "./gradlew test",
                outputPreview = "ok",
                status = ToolCallStatus.SUCCEEDED,
                durationLabel = "1.2s",
            ),
        )
        val withToolCalls = base.copy(
            items = listOf(toolItem, toolItem.copy(id = "tool-2")),
            unreadBelowCount = 4,
        )
        val sliceAfter = buildThreadComposerRenderSlice(
            state = withToolCalls,
            sendAllowed = true,
            sendBlockedReason = null,
            placeholderOverride = null,
            hasPendingApproval = false,
            dictationActive = false,
        )

        assertEquals(
            "Incoming tool-call feed items must not change ThreadComposerRenderSlice",
            sliceBefore,
            sliceAfter,
        )
    }

    @Test
    fun botComposerRenderSliceIsInvariantAcrossIncomingBotToolActivityUpdates() {
        val snap1 = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac",
            isOnline = true,
            entries = emptyList(),
            routines = emptyList(),
            environmentId = "env-1",
            activeThreadId = "thr-bot-1",
            activeRunId = "run-1",
            attachmentsSupported = true,
            maxUploadBytes = COMPOSER_MAX_FILE_BYTES,
        )
        val state1 = GoatBotFullUiState(
            loadState = GoatBotLoadState.Loaded(snap1),
            composerText = "안녕하세요",
        )
        val slice1 = buildGoatBotComposerRenderSlice(state1, botName = "GOAT Bot")

        val snap2 = snap1.copy(
            entries = listOf(
                GoatBotEntry.Bot(
                    id = "bot-1",
                    createdAtMillis = 100L,
                    text = "Checking tool output...",
                ),
            ),
            workTasks = listOf(
                GoatBotWorkTask(
                    taskId = "wt-1",
                    title = "Tool call",
                    section = GoatBotWorkSection.RUNNING,
                    statusLabel = "Running",
                ),
            ),
        )
        val state2 = state1.copy(
            loadState = GoatBotLoadState.Loaded(snap2),
            rows = listOf(
                GoatBotChatRow.Item(
                    entry = snap2.entries.first(),
                    position = GoatBotGroupPosition.SINGLE,
                    showReceipt = false,
                ),
            ),
        )
        val slice2 = buildGoatBotComposerRenderSlice(state2, botName = "GOAT Bot")

        assertEquals(
            "Incoming bot transcript/work updates must not change GoatBotComposerRenderSlice",
            slice1,
            slice2,
        )
    }

    // ---- Part B (P1): Inline Markdown Videos & Video Attachment Parity ----

    @Test
    fun markdownVideoSourceDetectionMatchesRnExtensionsAndExcludesNonVideos() {
        assertTrue(isMarkdownVideoSource("clip.mp4"))
        assertTrue(isMarkdownVideoSource("/Users/jun/demo.MOV?token=1#t=5"))
        assertTrue(isMarkdownVideoSource("https://cdn.example.com/walkthrough.webm"))
        assertTrue(isMarkdownVideoSource("~/recordings/screen.m4v"))
        assertTrue(isMarkdownVideoSource("recording.mkv"))
        assertTrue(isMarkdownVideoSource("data:video/mp4;base64,AAAA"))

        assertFalse(isMarkdownVideoSource("screenshot.png"))
        assertFalse(isMarkdownVideoSource("diagram.svg"))
        assertFalse(isMarkdownVideoSource("src/index.ts"))
        assertFalse(isMarkdownVideoSource("clip.mp4:12"))
        assertFalse(isMarkdownVideoSource("report.pdf"))
        assertFalse(isMarkdownVideoSource(""))
    }

    @Test
    fun splitMarkdownParagraphMediaParsesMarkdownVideoHtmlVideoAndStandaloneLinks() {
        // 1. Markdown image-syntax video embed mixed with prose
        val mixed = splitMarkdownParagraphMedia("Before ![Walkthrough](clips/demo.mp4) after")
        assertEquals(3, mixed.size)
        assertEquals(MarkdownParagraphSegment.Text("Before"), mixed[0])
        val video1 = mixed[1] as MarkdownParagraphSegment.Video
        assertEquals("clips/demo.mp4", video1.source)
        assertEquals("Walkthrough", video1.label)
        assertEquals("video/mp4", video1.mimeType)
        assertEquals(MarkdownParagraphSegment.Text("after"), mixed[2])

        // 2. HTML <video> tag (direct src and nested <source>)
        val htmlDirect = splitMarkdownParagraphMedia(
            """<video src="/Users/jun/goat-image-test/html-clip.mp4" title="HTML clip"></video>""",
        )
        assertEquals(1, htmlDirect.size)
        val htmlVid = htmlDirect[0] as MarkdownParagraphSegment.Video
        assertEquals("/Users/jun/goat-image-test/html-clip.mp4", htmlVid.source)
        assertEquals("HTML clip", htmlVid.label)

        val htmlNested = splitMarkdownParagraphMedia(
            """<video controls><source src="https://cdn.example.com/reel.webm" type="video/webm"></video>""",
        )
        assertEquals(1, htmlNested.size)
        val nestedVid = htmlNested[0] as MarkdownParagraphSegment.Video
        assertEquals("https://cdn.example.com/reel.webm", nestedVid.source)
        assertEquals("video/webm", nestedVid.mimeType)

        // 3. Standalone video link [label](clip.mov) and bare https://.../clip.mp4
        val standaloneMdLink = splitMarkdownParagraphMedia("[Demo reel](recordings/reel.mov)")
        assertEquals(1, standaloneMdLink.size)
        val standaloneVid = standaloneMdLink[0] as MarkdownParagraphSegment.Video
        assertEquals("recordings/reel.mov", standaloneVid.source)
        assertEquals("Demo reel", standaloneVid.label)
        assertEquals("video/quicktime", standaloneVid.mimeType)

        val bareUrl = splitMarkdownParagraphMedia("https://cdn.example.com/screen.mp4")
        assertEquals(1, bareUrl.size)
        assertTrue(bareUrl[0] is MarkdownParagraphSegment.Video)

        // 4. Inline video link inside prose stays text (RN standalone-only link promotion)
        val inlineLinkInProse = splitMarkdownParagraphMedia("See [demo](clip.mp4) for details.")
        assertEquals(1, inlineLinkInProse.size)
        assertTrue(inlineLinkInProse[0] is MarkdownParagraphSegment.Text)

        // 5. Code spans must never be parsed as video embeds
        val codeSpan = splitMarkdownParagraphMedia("""Use `![fake](a.mp4)` or `<video src="b.mp4"></video>`.""")
        assertEquals(1, codeSpan.size)
        assertTrue(codeSpan[0] is MarkdownParagraphSegment.Text)
    }

    @Test
    fun collectMarkdownImagesExcludesVideoEmbedsFromLightboxGallery() {
        val blocks = listOf(
            RichBlock.Paragraph(
                text = "![Photo](shot.png)\n![Clip](demo.mp4)\n![Second](two.webp)",
                sourceOffset = 0,
            ),
        )
        val images = collectMarkdownImages(blocks)
        assertEquals(listOf("shot.png", "two.webp"), images.map { it.source })
    }

    @Test
    fun inlineVideoControllerSupportsDirectRemoteUriAndCleansUpTempFiles() {
        val cacheDir = Files.createTempDirectory("b17-inline-video").toFile()
        val controller = InlineVideoController(cacheDir)
        try {
            assertTrue(controller.tryMarkLoading())
            controller.onDirectUriReady("https://cdn.example.com/demo.mp4")
            assertEquals(InlineVideoPhase.PLAYING, controller.state.value.phase)
            assertEquals("https://cdn.example.com/demo.mp4", controller.state.value.directUri)
            assertNull(controller.state.value.videoFile)

            controller.markError()
            assertEquals(InlineVideoPhase.ERROR, controller.state.value.phase)
            assertNull(controller.state.value.directUri)
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun videoAttachmentMimeInferenceValidationAndBotPickerParity() {
        // MIME inference preserves mp4, quicktime (.mov), and webm even when ContentResolver returns null.
        assertEquals("video/mp4", inferVideoMimeType("clip.mp4", null))
        assertEquals("video/quicktime", inferVideoMimeType("capture.MOV", null))
        assertEquals("video/webm", inferVideoMimeType("recording.webm", ""))
        assertEquals("video/quicktime", inferVideoMimeType("clip", "video/quicktime"))

        // Thread/NewTask validation stages mp4, mov, webm as FILE with exact MIME types.
        val picked = validatePickedMediaCandidates(
            existingCount = 0,
            maxVideoBytes = COMPOSER_MAX_FILE_BYTES,
            candidates = listOf(
                CandidateAttachmentInput("v1", "a.mp4", "content://m/1", null, 2048L, isVideo = true),
                CandidateAttachmentInput("v2", "b.mov", "content://m/2", null, 4096L, isVideo = true),
                CandidateAttachmentInput("v3", "c.webm", "content://m/3", "video/webm", 8192L, isVideo = true),
            ),
        )
        assertNull(picked.error)
        assertEquals(3, picked.accepted.size)
        assertEquals(listOf("video/mp4", "video/quicktime", "video/webm"), picked.accepted.map { it.mimeType })
        assertTrue(picked.accepted.all { it.kind == AttachmentKind.FILE })
        assertTrue(picked.accepted.all { isComposerVideoAttachment(it) })

        // Bot Chat picker upgrades to ImageAndVideo when attachments + maxUploadBytes are supported, ImageOnly otherwise.
        assertEquals(
            ActivityResultContracts.PickVisualMedia.ImageAndVideo,
            resolveGoatBotMediaPickerType(attachmentsSupported = true, maxUploadBytes = COMPOSER_MAX_FILE_BYTES),
        )
        assertEquals(
            ActivityResultContracts.PickVisualMedia.ImageOnly,
            resolveGoatBotMediaPickerType(attachmentsSupported = true, maxUploadBytes = null),
        )
        assertEquals(
            ActivityResultContracts.PickVisualMedia.ImageOnly,
            resolveGoatBotMediaPickerType(attachmentsSupported = false, maxUploadBytes = COMPOSER_MAX_FILE_BYTES),
        )

        // Bot Chat Photo Library pick of a video MUST NOT set isImage = true (which crashed LiveAttachmentUpload!).
        val botVideoResult = resolveGoatBotDraftAttachmentCandidate(
            id = "bot-vid-1",
            name = "walkthrough.mov",
            uriString = "content://media/video/1",
            mimeType = null,
            sizeBytes = 1024L * 1024L,
            fromVisualMediaPicker = true,
            maxVideoBytes = COMPOSER_MAX_FILE_BYTES,
        )
        assertNull(botVideoResult.errorMessage)
        assertNotNull(botVideoResult.attachment)
        assertFalse("Picked video must have isImage = false", botVideoResult.attachment!!.isImage)
        assertEquals("video/quicktime", botVideoResult.attachment!!.mimeType)

        // Oversized video in Bot Chat is rejected cleanly instead of crashing upload.
        val oversizedBotVideo = resolveGoatBotDraftAttachmentCandidate(
            id = "bot-vid-big",
            name = "huge.mp4",
            uriString = "content://media/video/2",
            mimeType = "video/mp4",
            sizeBytes = COMPOSER_MAX_FILE_BYTES + 1L,
            fromVisualMediaPicker = true,
            maxVideoBytes = COMPOSER_MAX_FILE_BYTES,
        )
        assertNull(oversizedBotVideo.attachment)
        assertNotNull(oversizedBotVideo.errorMessage)

        // LiveGoatRichContentHost infers video MIME types & expands ~/ relative to workspace CWD.
        assertEquals("video/mp4", LiveGoatRichContentHost.inferMediaMimeFromName("clip.mp4"))
        assertEquals("video/quicktime", LiveGoatRichContentHost.inferMediaMimeFromName("clip.mov"))
        assertEquals("video/webm", LiveGoatRichContentHost.inferMediaMimeFromName("clip.webm"))
        assertEquals(
            "/Users/jun/clips/demo.mp4",
            LiveGoatRichContentHost.expandHomeRelativeMediaPath("~/clips/demo.mp4", "/Users/jun/Developer/goat"),
        )
    }

    @Test
    fun sourceGuardsEnsureNoHardcodedImageOnlyInBotComposerAndTextFieldValueInCapsule() {
        val capsule = File("src/main/java/si/goat/mobile/designsystem/components/GoatComposerCapsule.kt").readText()
        assertTrue(
            "GoatComposerFieldText must use ComposerTextFieldSynchronizer with TextFieldValue",
            capsule.contains("ComposerTextFieldSynchronizer") && capsule.contains("TextFieldValue"),
        )

        val botComposer = File("src/main/java/si/goat/mobile/features/bots/chat/GoatBotComposerBar.kt").readText()
        assertFalse(
            "GoatBotComposerBar must not hardcode PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)",
            botComposer.contains("PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)"),
        )
    }

    // ---- C-Gate R1 Regression Guards ----

    @Test
    fun htmlVideoScannerHandlesSelfClosingSourceAndMalformedSlashesWithoutHanging() {
        val selfClosingSource = splitMarkdownParagraphMedia(
            """<video controls><source src="clip.mp4" /></video>""",
        )
        assertEquals(1, selfClosingSource.size)
        val vid = selfClosingSource[0] as MarkdownParagraphSegment.Video
        assertEquals("clip.mp4", vid.source)
        assertEquals("video/mp4", vid.mimeType)

        // Malformed bare slashes must terminate immediately and fall back to text without hanging.
        val malformed = splitMarkdownParagraphMedia("""<video controls / ></video>""")
        assertEquals(1, malformed.size)
        assertTrue(malformed[0] is MarkdownParagraphSegment.Text)

        // Forbidden schemes and traversal paths inside <video> are rejected.
        val unsafeCases = listOf(
            """<video src="javascript:alert(1)"></video>""",
            """<video src="file:///etc/passwd"></video>""",
            """<video src="content://media/external/video/1"></video>""",
            """<video src="../../secret.mp4"></video>""",
            """<video src="https://evil.com\@good.com/clip.mp4"></video>""",
        )
        for (html in unsafeCases) {
            val segs = splitMarkdownParagraphMedia(html)
            assertEquals("Unsafe HTML video must not promote to player: $html", 1, segs.size)
            assertTrue("Unsafe HTML video must stay text: $html", segs[0] is MarkdownParagraphSegment.Text)
        }
        assertFalse(isDirectRemoteVideoUrl("https://evil.com\\@good.com/clip.mp4"))
        assertFalse(isDirectRemoteVideoUrl("https://user@evil.com/clip.mp4"))
        assertFalse(isAllowedMarkdownVideoHref("javascript:alert(1)"))
        assertFalse(isAllowedMarkdownVideoHref("file:///etc/passwd"))
        assertEquals(
            "~/../other/secret.mp4",
            LiveGoatRichContentHost.expandHomeRelativeMediaPath("~/../other/secret.mp4", "/Users/jun/repo"),
        )
    }

    @Test
    fun composerSyncPreviewExternalIsPureAcrossAbortedFramesAndTrackersPreserveMidSendTyping() {
        val sync = ComposerTextFieldSynchronizer(initialText = "hello", initialExternalRevision = 0L)
        // Simulated aborted composition frame: previewExternal returns "" without mutating internal state.
        val abortedPreview = sync.previewExternal(externalText = "", externalRevision = 1L)
        assertEquals("", abortedPreview.text)
        assertEquals("previewExternal must not mutate snapshot value before SideEffect commit", "hello", sync.value.text)

        // Retry frame sees the exact same revision bump and commits cleanly.
        val retryPreview = sync.previewExternal(externalText = "", externalRevision = 1L)
        assertEquals("", retryPreview.text)
        sync.commitExternal(externalText = "", externalRevision = 1L)
        assertEquals("", sync.value.text)

        // Bot clear tracker: sendFollowUp / mid-send typing keeps composerText non-empty -> NO revision bump.
        val botTracker = GoatBotExternalClearTracker(initialSendGeneration = 0)
        assertEquals(0L, botTracker.previewRevision(sendGeneration = 1, composerText = "계속 입력중"))
        botTracker.commit(sendGeneration = 1, composerText = "계속 입력중")
        // Send clearing composerText to "" -> bumps revision.
        assertEquals(1L, botTracker.previewRevision(sendGeneration = 2, composerText = ""))
        botTracker.commit(sendGeneration = 2, composerText = "")

        // Thread clear tracker: Send clear AND popover /clear both bump revision cleanly.
        val threadTracker = ThreadComposerExternalRevisionTracker(
            initialSending = false,
            initialPopoverVisible = true,
            initialDraftText = "/clear",
        )
        assertEquals(1L, threadTracker.previewRevision(isSending = false, hasVisiblePopover = false, draftText = ""))
        threadTracker.commit(isSending = false, hasVisiblePopover = false, draftText = "")
        threadTracker.commit(isSending = true, hasVisiblePopover = false, draftText = "hi")
        assertEquals(2L, threadTracker.previewRevision(isSending = false, hasVisiblePopover = false, draftText = ""))

        // Multi-link paragraphs with trailing links must NOT be mistaken for standalone video links (C-Gate R2 P1 #1).
        val multiAngle = splitMarkdownParagraphMedia("[demo](<clip.mp4>) and [docs](README.md)")
        assertEquals(1, multiAngle.size)
        assertEquals(MarkdownParagraphSegment.Text("[demo](<clip.mp4>) and [docs](README.md)"), multiAngle[0])

        val multiSpaced = splitMarkdownParagraphMedia("[demo](clip.mp4 ) and [docs](README.md)")
        assertEquals(1, multiSpaced.size)
        assertEquals(MarkdownParagraphSegment.Text("[demo](clip.mp4 ) and [docs](README.md)"), multiSpaced[0])

        // Standalone link with angle brackets and optional title DOES promote cleanly.
        val standaloneAngle = splitMarkdownParagraphMedia("""[demo](<clips/demo.mp4> "Walkthrough")""")
        assertEquals(1, standaloneAngle.size)
        assertEquals("clips/demo.mp4", (standaloneAngle[0] as MarkdownParagraphSegment.Video).source)

        // Thread clear tracker: closing popover with non-empty `@foo ` (Space + Hangul typing) must NOT bump revision (C-Gate R2 P1 #4).
        val popoverTypingTracker = ThreadComposerExternalRevisionTracker(
            initialSending = false,
            initialPopoverVisible = true,
            initialDraftText = "@foo",
        )
        assertEquals(
            0L,
            popoverTypingTracker.previewRevision(isSending = false, hasVisiblePopover = false, draftText = "@foo "),
        )
        popoverTypingTracker.commit(isSending = false, hasVisiblePopover = false, draftText = "@foo ")

        // Direct-to-disk streaming in InlineVideoController publishes PLAYING and deletes temp file on release/error (C-Gate R2 P1 #3).
        val diskCache = Files.createTempDirectory("b17-direct-disk-video").toFile()
        val diskController = InlineVideoController(diskCache, aspectRatioProber = { 16f / 9f })
        try {
            runBlocking {
                assertTrue(diskController.tryMarkLoading())
                diskController.loadViaDirectDisk("walkthrough.mp4") { sink ->
                    sink.writeBytes(byteArrayOf(0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70))
                    HostCallResult.Success("walkthrough.mp4" to "video/mp4")
                }
            }
            assertEquals(InlineVideoPhase.PLAYING, diskController.state.value.phase)
            val streamedFile = diskController.state.value.videoFile
            assertNotNull(streamedFile)
            assertTrue(streamedFile!!.isFile)
            diskController.release()
            assertFalse("Streamed temp file must be deleted on release", streamedFile.exists())

            val failController = InlineVideoController(diskCache)
            runBlocking {
                assertTrue(failController.tryMarkLoading())
                failController.loadViaDirectDisk("broken.mp4") { sink ->
                    sink.writeBytes(byteArrayOf(1, 2, 3))
                    HostCallResult.Failure(HostCallError(code = "not_found"))
                }
            }
            assertEquals(InlineVideoPhase.ERROR, failController.state.value.phase)
            assertNull(failController.state.value.videoFile)
        } finally {
            diskCache.deleteRecursively()
        }

        // Unreadable / 0-byte and oversized generic files rejected cleanly in Bot composer.
        val emptyBotVideo = resolveGoatBotDraftAttachmentCandidate(
            id = "e1",
            name = "empty.mp4",
            uriString = "content://m/empty",
            mimeType = "video/mp4",
            sizeBytes = 0L,
            fromVisualMediaPicker = true,
            maxVideoBytes = COMPOSER_MAX_FILE_BYTES,
        )
        assertNull(emptyBotVideo.attachment)
        assertNotNull(emptyBotVideo.errorMessage)

        val oversizedDoc = resolveGoatBotDraftAttachmentCandidate(
            id = "d1",
            name = "archive.zip",
            uriString = "content://m/doc",
            mimeType = "application/zip",
            sizeBytes = COMPOSER_MAX_FILE_BYTES + 1L,
            fromVisualMediaPicker = false,
            maxVideoBytes = COMPOSER_MAX_FILE_BYTES,
        )
        assertNull(oversizedDoc.attachment)
        assertNotNull(oversizedDoc.errorMessage)
    }
}
