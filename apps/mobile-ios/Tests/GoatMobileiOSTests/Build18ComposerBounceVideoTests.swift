import Foundation
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

/// Build 18 regression & RN-parity tests covering:
/// - Part A (P0): Composer typing / Korean Hangul IME / focus stability across incoming tool calls.
/// - Part B (P1): Inline Markdown video player (`ThreadMarkdownVideoView`) and video attachment parity.
@MainActor
final class Build18ComposerBounceVideoTests: XCTestCase {
    private static var sourcesRootURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources")
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.sourcesRootURL.appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - Part A (P0): Composer Bounce / IME / Focus Stability

    func testComposerTextEditorGuardsToolCallRerendersDuringActiveIMEAndTyping() throws {
        let source = try readSource("Features/Threads/Detail/ComposerTextEditor.swift")
        XCTAssertTrue(
            source.contains("externalMutationRevision"),
            "ComposerTextEditor must track externalMutationRevision so tool-call re-renders never clobber active typing"
        )
        XCTAssertTrue(
            source.contains("guard textView.markedTextRange == nil else { return }"),
            "textViewDidChangeSelection must not mutate SwiftUI selection state while IME markedTextRange is active"
        )
        XCTAssertTrue(
            source.contains("if uiView.isScrollEnabled != shouldScroll"),
            "sizeThatFits must not unconditionally mutate isScrollEnabled on every layout probe"
        )
        XCTAssertTrue(
            source.contains("lastAppliedTextColor"),
            "updateUIView must guard UIKit textColor/tintColor/placeholder mutations so unchanged tool-call renders never disturb IME"
        )
    }

    func testThreadComposerBarTracksExternalMutationsWithoutDroppingFocusOnToolCalls() throws {
        let barSource = try readSource("Features/Threads/Detail/ThreadComposerBarView.swift")
        XCTAssertTrue(
            barSource.contains("externalMutationRevision"),
            "ThreadComposerBarView must pass externalMutationRevision into ComposerTextEditor"
        )
        XCTAssertTrue(
            barSource.contains("ComposerDraftOriginTracker"),
            "ThreadComposerBarView must use ComposerDraftOriginTracker to separate user typing from external draft mutations"
        )
        XCTAssertFalse(
            barSource.contains(".onChange(of: viewModel.sendErrorMessage)"),
            "Unrelated sendErrorMessage changes must NEVER bump externalMutationRevision and disturb IME"
        )
        let columnSource = try readSource("Features/Threads/Detail/ThreadComposerColumn.swift")
        XCTAssertTrue(
            columnSource.contains("abs("),
            "ThreadComposerColumn geometry observers must ignore subpixel jitter during tool-call refreshes"
        )
    }

    func testExternalSyncStateNeverClobbersOrUnmarksKoreanHangulOnStaleToolCallRerenders() {
        var state = ComposerIMESyncEngine.ExternalSyncState(initialText: "", initialExternalRevision: 0)

        // User begins Korean Hangul IME composition ("ㄴ" -> "네") while first responder.
        state.recordLocalChange("ㄴ")
        // Tool call triggers updateUIView before SwiftUI echoes "ㄴ": stale bindingText is still "".
        let staleEmpty = state.resolveExternalUpdate(
            bindingText: "",
            viewText: "ㄴ",
            hasMarkedText: true,
            isFirstResponder: true,
            externalMutationRevision: 0
        )
        XCTAssertEqual(staleEmpty, .noop, "Stale empty binding from tool call must NEVER unmark or wipe Hangul jamo")

        state.recordLocalChange("네")
        // Another tool-call re-render delivers stale earlier echo "ㄴ" while view already holds "네".
        let staleEarlier = state.resolveExternalUpdate(
            bindingText: "ㄴ",
            viewText: "네",
            hasMarkedText: true,
            isFirstResponder: true,
            externalMutationRevision: 0
        )
        XCTAssertEqual(staleEarlier, .noop, "Stale earlier Hangul echo must NEVER revert view text")

        // SwiftUI finally catches up to "네".
        let caughtUp = state.resolveExternalUpdate(
            bindingText: "네",
            viewText: "네",
            hasMarkedText: true,
            isFirstResponder: true,
            externalMutationRevision: 0
        )
        XCTAssertEqual(caughtUp, .noop)

        // User keeps typing rapidly ("네 확" -> "네 확인") with markedTextRange active.
        state.recordLocalChange("네 확")
        state.recordLocalChange("네 확인")
        let staleMidWord = state.resolveExternalUpdate(
            bindingText: "네",
            viewText: "네 확인",
            hasMarkedText: true,
            isFirstResponder: true,
            externalMutationRevision: 0
        )
        XCTAssertEqual(staleMidWord, .noop)

        // Explicit programmatic clear on Send (externalMutationRevision bumped) MUST unmark and clear.
        let sendClear = state.resolveExternalUpdate(
            bindingText: "",
            viewText: "네 확인",
            hasMarkedText: true,
            isFirstResponder: true,
            externalMutationRevision: 1,
            tracksExternalMutations: true
        )
        XCTAssertEqual(sendClear, .unmarkAndSetText(""))
    }

    func testLongHangulTypingBurstOver30EventsNeverClobbersOnDelayedStaleBindingAndOriginTrackerSeparatesExternalMutations() {
        var state = ComposerIMESyncEngine.ExternalSyncState(initialText: "", initialExternalRevision: 0)
        // Simulate 30 Hangul jamo/syllable mutations (exceeding old 16-entry buffer) while tool calls stall SwiftUI.
        var composed = ""
        for i in 1...30 {
            composed += (i % 2 == 0) ? "가" : "ㄱ"
            state.recordLocalChange(composed)
        }
        // Delayed stale empty binding arrives while markedTextRange is active: MUST NOT wipe draft.
        XCTAssertEqual(
            state.resolveExternalUpdate(
                bindingText: "",
                viewText: composed,
                hasMarkedText: true,
                isFirstResponder: true,
                externalMutationRevision: 0,
                tracksExternalMutations: true
            ),
            .noop
        )
        // Delayed stale non-empty binding arrives after syllable commits: MUST NOT revert draft.
        XCTAssertEqual(
            state.resolveExternalUpdate(
                bindingText: "ㄱ가",
                viewText: composed,
                hasMarkedText: false,
                isFirstResponder: true,
                externalMutationRevision: 0,
                tracksExternalMutations: true
            ),
            .noop
        )

        // ComposerDraftOriginTracker cleanly distinguishes user keystrokes vs external mutations.
        let tracker = ComposerDraftOriginTracker()
        tracker.recordEditorEmit("안")
        tracker.recordEditorEmit("안녕")
        XCTAssertTrue(tracker.consumeEditorEmitIfMatching("안"))
        XCTAssertTrue(tracker.consumeEditorEmitIfMatching("안녕"))
        // External clear (Send / startSideChat) or restore (restoreFailedDraft) returns false -> bumps revision.
        XCTAssertFalse(tracker.consumeEditorEmitIfMatching(""))
        XCTAssertFalse(tracker.consumeEditorEmitIfMatching("Restored after failure"))
    }

    func testExternalSyncStateProtectsRapidNonIMETypingAndBackspaceFromStaleRerenders() {
        var state = ComposerIMESyncEngine.ExternalSyncState(initialText: "", initialExternalRevision: 0)

        state.recordLocalChange("a")
        state.recordLocalChange("ab")
        state.recordLocalChange("abc")

        // Tool-call render delivers stale "" then stale "a" then stale "ab" while view has "abc".
        XCTAssertEqual(
            state.resolveExternalUpdate(
                bindingText: "",
                viewText: "abc",
                hasMarkedText: false,
                isFirstResponder: true,
                externalMutationRevision: 0
            ),
            .noop
        )
        XCTAssertEqual(
            state.resolveExternalUpdate(
                bindingText: "a",
                viewText: "abc",
                hasMarkedText: false,
                isFirstResponder: true,
                externalMutationRevision: 0
            ),
            .noop
        )
        XCTAssertEqual(
            state.resolveExternalUpdate(
                bindingText: "ab",
                viewText: "abc",
                hasMarkedText: false,
                isFirstResponder: true,
                externalMutationRevision: 0
            ),
            .noop
        )

        // User backspaces to "" and a stale "abc" render arrives: must NOT resurrect deleted text.
        state.recordLocalChange("")
        XCTAssertEqual(
            state.resolveExternalUpdate(
                bindingText: "abc",
                viewText: "",
                hasMarkedText: false,
                isFirstResponder: true,
                externalMutationRevision: 0
            ),
            .noop
        )

        // Mention / Slash programmatic insert with bumped revision applies immediately.
        XCTAssertEqual(
            state.resolveExternalUpdate(
                bindingText: "@README.md ",
                viewText: "",
                hasMarkedText: false,
                isFirstResponder: true,
                externalMutationRevision: 2
            ),
            .setText("@README.md ")
        )

        // Unfocused draft restore applies cleanly.
        var unfocused = ComposerIMESyncEngine.ExternalSyncState(initialText: "", initialExternalRevision: 0)
        XCTAssertEqual(
            unfocused.resolveExternalUpdate(
                bindingText: "Restored draft",
                viewText: "",
                hasMarkedText: false,
                isFirstResponder: false,
                externalMutationRevision: 0
            ),
            .setText("Restored draft")
        )
    }

    func testComposerFocusHookPolicyProtectsActiveIMEComposition() {
        XCTAssertTrue(ComposerFocusHookPolicy.shouldApplySelection(acceptsInput: true, hasMarkedText: false))
        XCTAssertFalse(ComposerFocusHookPolicy.shouldApplySelection(acceptsInput: true, hasMarkedText: true))
        XCTAssertFalse(ComposerFocusHookPolicy.shouldApplySelection(acceptsInput: false, hasMarkedText: false))
    }

    func testIncomingToolCallRefreshesPreserveDraftAndNeverTriggerBlurOrHideComposer() async {
        let threadID = "thr-ios-scaffold"
        let client = PreviewGoatCoreClient(
            messagesByThreadID: [
                threadID: [
                    ThreadMessageItem(
                        id: "msg-user-1",
                        role: .user,
                        authorLabel: "You",
                        body: "Run the checks",
                        timestampLabel: "Now",
                        isStreaming: false
                    ),
                ],
            ]
        )
        let viewModel = ThreadDetailViewModel(threadID: threadID, client: client)
        await viewModel.load()
        XCTAssertFalse(viewModel.isComposerSlotHidden)
        viewModel.draftText = "툴콜 실행 중에도 한글 입력이 절대 튕기면 안 됨"

        // Simulate 3 sequential incoming tool-call updates while user is typing.
        for step in 1...3 {
            let tools = (0..<step).map { idx in
                ThreadToolCallCard(
                    id: "tool-\(idx)",
                    toolName: "shell",
                    status: idx == step - 1 ? .running : .succeeded,
                    durationLabel: "0.2s",
                    argumentsPreview: "step \(idx)",
                    outputPreview: "ok"
                )
            }
            let toolMessage = ThreadMessageItem(
                id: "msg-tool-\(step)",
                role: .assistant,
                authorLabel: "Assistant",
                body: "Working on tool step \(step)",
                timestampLabel: "Now",
                isStreaming: true,
                toolCalls: tools
            )
            client.lock.withLock {
                client.streamingActiveByThreadID[threadID] = true
                client.messagesByThreadID[threadID, default: []].append(toolMessage)
            }
            await viewModel.refreshSilently(afterSave: false)
            XCTAssertEqual(viewModel.draftText, "툴콜 실행 중에도 한글 입력이 절대 튕기면 안 됨")
            XCTAssertEqual(viewModel.composerBlurRequests, 0)
            XCTAssertEqual(viewModel.keyboardDismissRequests, 0)
            XCTAssertFalse(viewModel.isComposerSlotHidden)
            XCTAssertNil(viewModel.composerFocusRequest)
        }
    }

    // MARK: - Part B (P1): Inline Markdown Video & Video Attachments RN Parity

    func testInlineMarkdownVideoViewExistsAndIsWiredIntoMarkdownImageAndRenderer() throws {
        let videoSource = try readSource("Features/Threads/Detail/ThreadMarkdownVideoView.swift")
        XCTAssertTrue(videoSource.contains("struct ThreadMarkdownVideoView"))
        XCTAssertTrue(videoSource.contains("AVPlayer"))
        XCTAssertTrue(videoSource.contains("AVAssetImageGenerator"))

        let imageSource = try readSource("Features/Threads/Detail/ThreadMarkdownImageView.swift")
        XCTAssertTrue(
            imageSource.contains("ThreadMarkdownVideoView("),
            "ThreadMarkdownImageView must render inline markdown video embeds with ThreadMarkdownVideoView instead of fileRow"
        )

        let rendererSource = try readSource("Features/Threads/Detail/ThreadMarkdownRenderer.swift")
        XCTAssertTrue(
            rendererSource.contains("ThreadMarkdownStandaloneVideoParser") || rendererSource.contains("splittingStandaloneVideos"),
            "ThreadMarkdownRenderer must render standalone markdown video links/embeds as inline video players"
        )
    }

    func testVideoPickersAllowVideosWhenCapabilitiesPermit() throws {
        let photoPickerSource = try readSource("Features/Threads/Detail/PhotoAttachmentPickerView.swift")
        XCTAssertFalse(
            photoPickerSource.contains("matching: .images,"),
            "PhotoAttachmentPickerView must not hardcode matching: .images when video selection is permitted"
        )

        let newTaskSource = try readSource("Features/Threads/NewTask/NewTaskDraftComposer.swift")
        XCTAssertFalse(
            newTaskSource.contains("matching: .images\n"),
            "NewTaskDraftComposer must not hardcode matching: .images when video selection is permitted"
        )

        let menuSource = try readSource("Features/Threads/Detail/ComposerAttachmentMenu.swift")
        XCTAssertTrue(
            menuSource.contains("allowsVideoSelection"),
            "ComposerAttachmentMenu must resolve video capability consistently for live & explicit capability hosts"
        )

        let draftFilesSource = try readSource("Features/Threads/NewTask/DraftAttachmentFiles.swift")
        XCTAssertTrue(
            draftFilesSource.contains("DraftAttachmentMediaMIME"),
            "DraftAttachmentFiles must normalize video MIME types (mp4/mov/webm/m4v)"
        )

        let sentSource = try readSource("Features/Threads/Detail/SentAttachmentActions.swift")
        XCTAssertTrue(
            sentSource.contains("DraftAttachmentMediaMIME") && sentSource.contains("ThreadVideoPosterCache"),
            "SentAttachmentActions must detect video extensions and render a video poster + fullscreen player"
        )
    }

    func testInlineVideoLayoutAndStandaloneMarkdownVideoParsingMatchRN() {
        // RN MediaVideoPlayer.tsx:213-228 aspect ratio clamping & maxWidth calculation.
        XCTAssertEqual(ThreadMarkdownVideoLayout.clampAspectRatio(nil), 16.0 / 9.0, accuracy: 0.001)
        XCTAssertEqual(ThreadMarkdownVideoLayout.clampAspectRatio(0), 16.0 / 9.0, accuracy: 0.001)
        XCTAssertEqual(ThreadMarkdownVideoLayout.clampAspectRatio(0.2), 9.0 / 16.0, accuracy: 0.001)
        XCTAssertEqual(ThreadMarkdownVideoLayout.clampAspectRatio(4.0), 16.0 / 9.0, accuracy: 0.001)
        XCTAssertEqual(ThreadMarkdownVideoLayout.resolveInlineMaxWidth(aspectRatio: 16.0 / 9.0), 480)
        XCTAssertEqual(ThreadMarkdownVideoLayout.resolveInlineMaxWidth(aspectRatio: 1.0), 360)
        XCTAssertEqual(ThreadMarkdownVideoLayout.resolveInlineMaxWidth(aspectRatio: 9.0 / 16.0), 203)
        XCTAssertEqual(
            ThreadMarkdownVideoLayout.displayTitle(title: "", sourcePath: "https://cdn.example.com/media/build%20demo.mp4?sig=1"),
            "build demo.mp4"
        )

        // Markdown image syntax for video resolves to a .video ThreadMediaItem.
        let embedImages = ThreadMarkdownImage.imagesOnly(in: "![Demo clip](recordings/demo.mp4)")
        XCTAssertEqual(embedImages, [ThreadMarkdownImage(alt: "Demo clip", source: "recordings/demo.mp4")])
        let gallery = ThreadMediaItem.gallery(embedImages ?? [], canLoadWorkspace: true)
        XCTAssertEqual(gallery.count, 1)
        XCTAssertEqual(gallery.first?.kind, .video)

        // Standalone video links & bare URLs split out of prose groups into inline video segments.
        XCTAssertEqual(
            ThreadMarkdownStandaloneVideoParser.video(in: "[Watch demo](clips/demo.mov)"),
            ThreadMarkdownImage(alt: "Watch demo", source: "clips/demo.mov")
        )
        XCTAssertEqual(
            ThreadMarkdownStandaloneVideoParser.video(in: "https://cdn.example.com/out/capture.webm"),
            ThreadMarkdownImage(alt: "capture.webm", source: "https://cdn.example.com/out/capture.webm")
        )
        XCTAssertEqual(
            ThreadMarkdownStandaloneVideoParser.video(in: "<https://cdn.example.com/out/capture.m4v>"),
            ThreadMarkdownImage(alt: "capture.m4v", source: "https://cdn.example.com/out/capture.m4v")
        )
        // Line-anchored file link, loopback URL, and multi-link line stay out of inline video embeds.
        XCTAssertNil(ThreadMarkdownStandaloneVideoParser.video(in: "[Clip](clips/demo.mp4#L10)"))
        XCTAssertNil(ThreadMarkdownStandaloneVideoParser.video(in: "http://localhost:8080/clip.mp4"))
        XCTAssertNil(ThreadMarkdownStandaloneVideoParser.video(in: "[a](foo.mp4)[b](bar.mp4)"))

        let blocks: [MarkdownBlock] = [
            .paragraph(id: 0, text: "Before video"),
            .paragraph(id: 1, text: "[Demo](clips/demo.mp4)"),
            .paragraph(id: 2, text: "After video"),
        ]
        let grouped = ThreadMarkdownProseGroupBuilder.group(blocks: blocks)
        let split = ThreadMarkdownRendererSegments.splittingStandaloneVideos(grouped)
        XCTAssertEqual(split.count, 3)
        if case .images(let id, let items) = split[1] {
            XCTAssertEqual(id, "video-1")
            XCTAssertEqual(items, [ThreadMarkdownImage(alt: "Demo", source: "clips/demo.mp4")])
        } else {
            XCTFail("Expected standalone video paragraph to split into .images video segment")
        }
    }

    func testVideoAttachmentCapabilitiesStagingAndMimeNormalization() throws {
        // Live default host capabilities allow videos; disabled uploads or disabled files without limit disallow.
        XCTAssertTrue(ComposerAttachmentPickers.allowsVideoSelection(for: ComposerAttachmentCapabilities()))
        XCTAssertTrue(ComposerAttachmentPickers.allowsVideoSelection(
            for: ComposerAttachmentCapabilities(fileAttachments: false, attachmentUploads: true, maxUploadBytes: 50_000_000)
        ))
        XCTAssertFalse(ComposerAttachmentPickers.allowsVideoSelection(
            for: ComposerAttachmentCapabilities(fileAttachments: true, attachmentUploads: false, maxUploadBytes: 50_000_000)
        ))
        XCTAssertFalse(ComposerAttachmentPickers.allowsVideoSelection(
            for: ComposerAttachmentCapabilities(fileAttachments: false, attachmentUploads: true, maxUploadBytes: nil)
        ))
        XCTAssertFalse(ComposerAttachmentPickers.allowsVideoSelection(
            for: ComposerAttachmentCapabilities(fileAttachments: true, attachmentUploads: true, maxUploadBytes: 0)
        ))
        XCTAssertFalse(PhotoAttachmentPickerView.allowsVideoSelection(for: nil))
        XCTAssertTrue(PhotoAttachmentPickerView.allowsVideoSelection(
            for: ComposerAttachmentCapabilities(fileAttachments: true, attachmentUploads: true, maxUploadBytes: 50_000_000)
        ))

        // MIME normalization across mp4, mov, webm, m4v (including Apple-unregistered .webm).
        XCTAssertEqual(DraftAttachmentMediaMIME.resolvedMimeType(rawMimeType: "application/octet-stream", fileName: "demo.mp4"), "video/mp4")
        XCTAssertEqual(DraftAttachmentMediaMIME.resolvedMimeType(rawMimeType: "application/octet-stream", fileName: "demo.mov"), "video/quicktime")
        XCTAssertEqual(DraftAttachmentMediaMIME.resolvedMimeType(rawMimeType: "application/octet-stream", fileName: "demo.webm"), "video/webm")
        XCTAssertEqual(DraftAttachmentMediaMIME.resolvedMimeType(rawMimeType: "", fileName: "demo.m4v"), "video/x-m4v")
        XCTAssertEqual(
            DraftAttachmentMediaMIME.preferredFileExtension(forMimeType: nil, isVideoHint: true, existingExtension: ""),
            "mp4"
        )
        XCTAssertEqual(
            DraftAttachmentMediaMIME.preferredFileExtension(forMimeType: "video/webm", isVideoHint: true, existingExtension: ""),
            "webm"
        )

        // Durable draft staging persists normalized video/webm MIME for generic-MIME .webm input.
        let tempRoot = FileManager.default.temporaryDirectory.appendingPathComponent("b18-video-draft-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempRoot, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let sourceFile = tempRoot.appendingPathComponent("capture.webm")
        try Data([0x1A, 0x45, 0xDF, 0xA3]).write(to: sourceFile)
        let files = DraftAttachmentFiles(attachmentsRoot: tempRoot.appendingPathComponent("durable", isDirectory: true))
        let item = ComposerAttachmentItem(
            id: "att-webm-1",
            fileName: "capture.webm",
            mimeType: "application/octet-stream",
            sizeLabel: "4 B",
            localURI: sourceFile.absoluteString
        )
        var stagingError: String?
        let persisted = files.durableAttachment(item, key: "env::thr", previous: []) { stagingError = $0.text }
        XCTAssertNil(stagingError)
        XCTAssertEqual(persisted.mimeType, "video/webm")
        let persistedURL = try XCTUnwrap(URL(string: persisted.localURI))
        XCTAssertTrue(FileManager.default.fileExists(atPath: persistedURL.path))

        // SentAttachmentMediaClassifier recognizes video attachments by MIME or extension.
        let octetWebm = ThreadMessageAttachment(id: "a1", kind: .file, name: "clip.webm", mimeType: "application/octet-stream", sizeBytes: 1024)
        let octetMp4 = ThreadMessageAttachment(id: "a2", kind: .file, name: "clip.mp4", mimeType: "application/octet-stream", sizeBytes: 1024)
        let pdf = ThreadMessageAttachment(id: "a3", kind: .file, name: "spec.pdf", mimeType: "application/pdf", sizeBytes: 1024)
        XCTAssertTrue(SentAttachmentMediaClassifier.isVideo(octetWebm))
        XCTAssertTrue(SentAttachmentMediaClassifier.isVideo(octetMp4))
        XCTAssertFalse(SentAttachmentMediaClassifier.isVideo(pdf))

        // Live Photos (image + movie companion types) must NEVER be misclassified as videos.
        XCTAssertFalse(DraftAttachmentMediaMIME.isPickedVideoContentTypes([.image, .movie]))
        XCTAssertFalse(DraftAttachmentMediaMIME.isPickedVideoContentTypes([.livePhoto, .quickTimeMovie]))
        XCTAssertTrue(DraftAttachmentMediaMIME.isPickedVideoContentTypes([.mpeg4Movie]))
        XCTAssertTrue(DraftAttachmentMediaMIME.isPickedVideoContentTypes([.quickTimeMovie]))
        XCTAssertTrue(DraftAttachmentMediaMIME.isPickedVideoContentTypes([.movie]))

        // Verify zero-copy video transfer, retry completion hooks, and non-nested SentVideoPosterCard buttons.
        let photoPickerSource = try readSource("Features/Threads/Detail/PhotoAttachmentPickerView.swift")
        XCTAssertTrue(photoPickerSource.contains("PickedVideoFileTransferable"))
        XCTAssertTrue(photoPickerSource.contains("onCommitVideos != nil"))

        let videoViewSource = try readSource("Features/Threads/Detail/ThreadMarkdownVideoView.swift")
        XCTAssertTrue(videoViewSource.contains("loader.markLoaded(mediaItem)"))
        XCTAssertTrue(videoViewSource.contains("loader.markFailed(mediaItem)"))

        let viewerSource = try readSource("Features/Threads/Detail/ThreadMediaViewer.swift")
        XCTAssertTrue(viewerSource.contains("loader.markLoaded(item)"))
        XCTAssertTrue(viewerSource.contains("loader.markFailed(item)"))

        let sentSource = try readSource("Features/Threads/Detail/SentAttachmentActions.swift")
        XCTAssertTrue(sentSource.contains("onPlay: { operation = .play }"))
        XCTAssertTrue(sentSource.contains(".onChange(of: isFullscreenPresented)"))
    }

    func testInlineMarkdownVideoRendersHeadlessInLightAndDark() throws {
        let markdown = """
        Here is the recording:

        ![Build demo](clips/demo.mp4)

        [Direct recording](https://cdn.example.com/media/direct.webm)
        """
        for (palette, scheme, label) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = ThreadMarkdownRendererView(markdown: markdown)
                .environment(\.threadWorkspaceMediaLoader, { _ in URL(fileURLWithPath: "/tmp/demo.mp4") })
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
                .padding(16)
                .frame(width: 393, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
                .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage, "Expected rendered inline video card in \(label)")
            XCTAssertGreaterThan(image.height, 200)
        }
    }
}
