import PhotosUI
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Layout mode for `GoatBotComposerBar` matching RN & `ThreadComposerBarView` (`ComposerCapsuleLayoutMode`):
/// switches cleanly to a 2-row expanded layout when attachments are staged, text has a newline, or
/// a long single-line draft wraps past compact height.
enum GoatBotComposerLayoutMode: Equatable, Sendable {
    case compactSingleRow
    case expandedTwoRow

    static func resolve(
        text: String,
        hasAttachments: Bool,
        hasWrappedCompactLine: Bool = false
    ) -> GoatBotComposerLayoutMode {
        if hasAttachments || text.contains("\n") || hasWrappedCompactLine {
            return .expandedTwoRow
        }
        return .compactSingleRow
    }
}

/// RN GoatBotComposer: "+" menu, message box, Stop or Send, in one floating 27pt capsule (MOBILE_COMPOSER.regular).
struct GoatBotComposerBar: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: GoatBotFullViewModel
    /// Headless renders draw the placeholder text instead of a live text field.
    let staticLayout: Bool

    @State private var showsPhotos = false
    @State private var photoSelection: [PhotosPickerItem] = []
    @State private var showsFiles = false
    @State private var showsCamera = false
    @State private var cameraGeneration = 0
    @State private var voiceDraftRevision = 0
    @State private var measuredFieldHeight: CGFloat = 0
    @State private var wrappedCompactLatchLength: Int?
    @State private var voice: VoiceInputViewModel = ComposerDictationEngine.makeVoiceInput()
    @FocusState private var isComposerFocused: Bool

    /// Matches RN & `NewTaskDraftComposer`: allows videos alongside photos whenever attachments are accepted.
    static func allowsVideoSelection(for viewModel: GoatBotFullViewModel) -> Bool {
        viewModel.bot?.acceptsAttachments == true
    }

    private var title: String { viewModel.bot?.name ?? "" }

    private var layoutMode: GoatBotComposerLayoutMode {
        GoatBotComposerLayoutMode.resolve(
            text: viewModel.composerText,
            hasAttachments: !viewModel.attachments.isEmpty,
            hasWrappedCompactLine: wrappedCompactLatchLength != nil
        )
    }

    var body: some View {
        VStack(spacing: 6) {
            suggestionMenu
            if !staticLayout {
                GoatBotTargetChipView(
                    target: viewModel.addressedBotTarget,
                    unknownHandle: viewModel.unknownBotHandle,
                    onClear: { viewModel.clearAddressedBotTarget() }
                )
                .padding(.horizontal, 12)
                ComposerDictationStatusRow(voice: voice)
                    .padding(.horizontal, 12)
            }
            composerCapsule
                // The box keeps its height; the menu above it gives way (P11O-06).
                .fixedSize(horizontal: false, vertical: true)
        }
        .onChange(of: viewModel.composerText) { _, nextText in
            voiceDraftRevision &+= 1
            updateWrapLatch(draftLength: nextText.count, editorHeight: measuredFieldHeight)
        }
        .onChange(of: viewModel.composerFocusRequestRevision) { _, _ in
            guard !staticLayout, viewModel.chatCanSend else { return }
            isComposerFocused = true
        }
    }

    private func updateWrapLatch(draftLength: Int, editorHeight: CGFloat) {
        let next = ComposerCapsuleLayoutMode.updatedWrapLatch(
            currentLatch: wrappedCompactLatchLength,
            draftLength: draftLength,
            measuredEditorHeight: editorHeight,
            wasExpanded: layoutMode == .expandedTwoRow
        )
        if next != wrappedCompactLatchLength {
            wrappedCompactLatchLength = next
        }
    }

    /// RN GoatBotSuggestTray: `$`, `@`, and `/` rows right above the box, shown while something matches.
    @ViewBuilder
    private var suggestionMenu: some View {
        let items = viewModel.composerSuggestions
        if !items.isEmpty {
            GoatBotSuggestTray(
                items: items,
                loadAvatar: viewModel.loadAvatar,
                onSelect: { viewModel.pickSuggestion($0) },
                onDismiss: { viewModel.dismissSuggestions() }
            )
            .padding(.horizontal, 12)
        }
    }

    private var composerCapsule: some View {
        let isExpanded = layoutMode == .expandedTwoRow
        let hasAttachments = !viewModel.attachments.isEmpty
        return GoatBotGlassGroup(spacing: 8) {
            VStack(alignment: .leading, spacing: 0) {
                if hasAttachments {
                    GoatBotAttachmentStrip(attachments: viewModel.attachments, staticLayout: staticLayout) {
                        viewModel.removeAttachment(id: $0)
                    }
                    .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
                    .padding(.top, 10)
                    .padding(.bottom, 2)
                }
                ComposerCapsuleLayout(
                    isExpanded: isExpanded,
                    hasStagedAttachments: hasAttachments
                ) {
                    attachSlot
                    field
                    modelPillButton(iconOnly: !isExpanded)
                    HStack(spacing: 0) {
                        dictationControl
                        trailingAction
                    }
                }
            }
            .padding(.vertical, ComposerCapsuleStyle.verticalPadding)
            .goatBotFloatingChrome(RoundedRectangle(cornerRadius: GoatTokens.Radius.composerCompact, style: .continuous))
            .animation(.snappy(duration: 0.18), value: layoutMode)
        }
        .padding(.horizontal, ComposerCapsuleStyle.horizontalScreenInset)
        .padding(.bottom, 8)
        .fileImporter(isPresented: $showsFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            switch result {
            case .success(let urls): viewModel.stageFiles(urls)
            case .failure: break
            }
        }
        #if os(iOS)
        .sheet(isPresented: $showsPhotos) {
            ComposerPhotoLibraryPicker(
                selectionLimit: max(1, GoatBotAttachmentLimits.maxCount - viewModel.attachments.count),
                includesVideos: Self.allowsVideoSelection(for: viewModel)
            ) { results in
                showsPhotos = false
                guard !results.isEmpty else { return }
                stagePickerResults(results)
            }
            .ignoresSafeArea()
        }
        .fullScreenCover(isPresented: $showsCamera) {
            GoatBotCameraPicker { data in
                if let data {
                    viewModel.stageData(
                        data,
                        fileName: "photo.jpg",
                        mimeType: "image/jpeg",
                        failureTitle: GoatBotChatCopy.takePhotoFailed,
                        expectedGeneration: cameraGeneration
                    )
                }
            }
            .ignoresSafeArea()
        }
        #else
        .photosPicker(
            isPresented: $showsPhotos,
            selection: $photoSelection,
            matching: Self.allowsVideoSelection(for: viewModel) ? .any(of: [.images, .videos]) : .images
        )
        .onChange(of: photoSelection) { _, items in stagePhotos(items) }
        #endif
    }

    /// Preserves `ComposerCapsuleLayout`'s 4-subview contract even when the "+" menu is hidden.
    @ViewBuilder
    private var attachSlot: some View {
        if viewModel.showsComposerMenuButton {
            if staticLayout { plusGlyph } else { plusMenu }
        } else {
            Color.clear
                .frame(width: 12, height: ComposerCapsuleStyle.compactRowHeight)
                .accessibilityHidden(true)
        }
    }

    @ViewBuilder
    private var field: some View {
        if staticLayout {
            Text(viewModel.composerText.isEmpty ? GoatBotChatCopy.placeholder(title) : viewModel.composerText)
                .font(.body)
                .foregroundStyle(viewModel.composerText.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            TextField(GoatBotChatCopy.placeholder(title), text: $viewModel.composerText, axis: .vertical)
                .font(.body)
                .lineLimit(1...6)
                .foregroundStyle(palette.foreground.color)
                .focused($isComposerFocused)
                .disabled(!viewModel.chatCanSend)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { newHeight in
                    measuredFieldHeight = newHeight
                    updateWrapLatch(draftLength: viewModel.composerText.count, editorHeight: newHeight)
                }
        }
    }

    /// The "+" as drawn at rest; ImageRenderer cannot draw a Menu, so headless renders use this.
    private var plusGlyph: some View {
        Image(systemName: "plus")
            .font(.system(size: 20, weight: .regular))
            .foregroundStyle(palette.icon.color)
            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            .opacity(viewModel.chatCanSend ? 1 : 0.5)
    }

    private var plusMenu: some View {
        Menu {
            ForEach(availableItems, id: \.self) { item in
                Button(role: item.isDestructive ? .destructive : nil) {
                    perform(item)
                } label: {
                    Label(item.title, systemImage: item.symbolName)
                }
            }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 20, weight: .regular))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Circle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .disabled(!viewModel.chatCanSend)
        .opacity(viewModel.chatCanSend ? 1 : 0.5)
        .accessibilityLabel(GoatBotChatCopy.addToMessage)
        .accessibilityHint(viewModel.chatCanSend ? "" : GoatBotChatCopy.addDisabledHint)
    }

    private var availableItems: [GoatBotComposerMenuItem] {
        #if os(iOS)
        return viewModel.composerMenuItems
        #else
        return viewModel.composerMenuItems.filter { $0 != .takePhoto }
        #endif
    }

    private func perform(_ item: GoatBotComposerMenuItem) {
        switch item {
        case .photoLibrary:
            Task { @MainActor in
                await Task.yield()
                showsPhotos = true
            }
        case .takePhoto: openCamera()
        case .chooseFiles: showsFiles = true
        case .newRoutine: viewModel.newRoutine()
        case .resetSession: Task { await viewModel.resetSession() }
        case .resetBotMemory: viewModel.requestResetBotMemory()
        }
    }

    private func openCamera() {
        #if os(iOS)
        if UIImagePickerController.isSourceTypeAvailable(.camera) {
            cameraGeneration = viewModel.generation
            showsCamera = true
        } else {
            viewModel.reportAttachmentFailure(
                title: GoatBotChatCopy.cameraUnavailableTitle,
                message: GoatBotChatCopy.cameraUnavailableMessage
            )
        }
        #endif
    }

    #if os(iOS)
    private func stagePickerResults(_ results: [PHPickerResult]) {
        let generation = viewModel.generation
        let limit = max(0, GoatBotAttachmentLimits.maxCount - viewModel.attachments.count)
        let capped = Array(results.prefix(limit))
        Task {
            for result in capped {
                do {
                    guard let url = try await ComposerAttachmentPickers.copyPickerItemToTemp(result.itemProvider) else { continue }
                    defer { try? FileManager.default.removeItem(at: url) }
                    let data = try Data(contentsOf: url)
                    let mime = GoatBotFullViewModel.mimeType(for: url)
                    viewModel.stageData(
                        data,
                        fileName: url.lastPathComponent,
                        mimeType: mime,
                        failureTitle: GoatBotChatCopy.attachFailed,
                        expectedGeneration: generation
                    )
                } catch {
                    viewModel.reportAttachmentFailure(
                        title: GoatBotChatCopy.attachFailed,
                        message: error.localizedDescription,
                        expectedGeneration: generation
                    )
                }
            }
        }
    }
    #endif

    private func stagePhotos(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        photoSelection = []
        let generation = viewModel.generation
        Task {
            for (index, item) in items.enumerated() {
                let type = item.supportedContentTypes.first
                let isVideo = DraftAttachmentMediaMIME.isPickedVideoContentTypes(item.supportedContentTypes)
                let ext = DraftAttachmentMediaMIME.preferredFileExtension(
                    forMimeType: type?.preferredMIMEType,
                    isVideoHint: isVideo,
                    existingExtension: type?.preferredFilenameExtension ?? ""
                )
                let prefix = isVideo ? "video" : "photo"
                let name = "\(prefix)-\(index + 1).\(ext)"
                let fallbackMime = isVideo ? "video/mp4" : "image/jpeg"
                do {
                    guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                    viewModel.stageData(
                        data,
                        fileName: name,
                        mimeType: type?.preferredMIMEType ?? fallbackMime,
                        failureTitle: GoatBotChatCopy.attachFailed,
                        expectedGeneration: generation
                    )
                } catch {
                    viewModel.reportAttachmentFailure(
                        title: GoatBotChatCopy.attachFailed,
                        message: "Failed to read '\(name)'.",
                        expectedGeneration: generation
                    )
                }
            }
        }
    }

    /// RN GoatBotModelPill (`iconOnly` in 1-row compact capsule, provider glyph + model label in 2-row expanded):
    /// matches `ThreadComposerBarView.modelPickerTrigger(iconOnly:)`. Opens the Model/Effort Picker sheet.
    private func modelPillButton(iconOnly: Bool) -> some View {
        let enabled = viewModel.canOpenModelPicker
        let modelText = viewModel.activeModelLabel?.trimmingCharacters(in: .whitespacesAndNewlines)
        let label = modelText.flatMap { $0.isEmpty ? nil : "Choose model, \($0)" } ?? "Choose model"
        return Button {
            viewModel.presentModelPicker()
        } label: {
            HStack(spacing: 4) {
                GoatProviderGlyph(
                    provider: viewModel.activeProviderID,
                    size: 16,
                    renderingMode: .monochrome,
                    decorative: true
                )
                .foregroundStyle(palette.icon.color)
                if !iconOnly, let modelText, !modelText.isEmpty {
                    Text(modelText)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                Image(systemName: "chevron.down")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, iconOnly ? 6 : 8)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.45)
        .accessibilityLabel(label)
        .accessibilityHint("Chooses the model")
    }

    @ViewBuilder
    private var dictationControl: some View {
        if staticLayout {
            Image(systemName: "mic")
                .font(.system(size: 17, weight: .regular))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .opacity(viewModel.chatCanSend ? 1 : 0.45)
        } else {
            let dictationDisabled = !viewModel.chatCanSend || viewModel.isLiveVoicePresented
            ComposerDictationControl(
                voice: voice,
                onStart: startDictation,
                onConfirm: finishDictation,
                onCancel: { Task { await voice.cancel() } }
            )
            .disabled(dictationDisabled)
            .opacity(dictationDisabled ? 0.45 : 1)
        }
    }

    private var botVoiceSnapshot: VoiceDraftSnapshot {
        let count = viewModel.composerText.count
        return VoiceDraftSnapshot(
            ownerKey: viewModel.chatID ?? viewModel.bot?.id ?? "goat-bot",
            text: viewModel.composerText,
            selectionStart: count,
            selectionEnd: count,
            revision: voiceDraftRevision
        )
    }

    private func commitTranscript(_ text: String, _ cursor: Int) {
        viewModel.composerText = text
    }

    private func startDictation() {
        Task {
            await voice.start(draftSnapshot: botVoiceSnapshot, readDraft: { botVoiceSnapshot }, onCommit: commitTranscript)
        }
    }

    private func finishDictation() {
        Task {
            _ = await voice.stopAndTranscribe(readCurrentDraft: { botVoiceSnapshot }, onCommit: commitTranscript)
        }
    }

    @ViewBuilder
    private var trailingAction: some View {
        let dictationButtons = ComposerDictationButtons.resolve(state: voice.state, isAvailable: voice.isAvailable)
        let resolvedAction = GoatBotComposerTrailingAction.resolve(
            showsStop: viewModel.showsStop,
            staticLayout: staticLayout,
            dictationButtons: dictationButtons,
            hasDraft: viewModel.hasDraft,
            chatCanSend: viewModel.chatCanSend,
            canSubmit: viewModel.canSubmit,
            liveVoiceTarget: viewModel.liveVoiceTarget,
            dictationPhase: voice.state.phase
        )
        switch resolvedAction {
        case .stop:
            Button {
                Task { await viewModel.stop() }
            } label: {
                Image(systemName: "stop.fill")
                    .font(.system(size: 13, weight: .bold))
                    .foregroundStyle(GoatHexColor(hex: 0xFFFFFF).color)
                    .frame(width: 34, height: 34)
                    .background(palette.danger.color, in: Circle())
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .disabled(viewModel.stopPending)
            .opacity(viewModel.stopPending ? 0.5 : 1)
            .accessibilityLabel(viewModel.stopPending ? GoatBotChatCopy.stopping(title) : GoatBotChatCopy.stop(title))
        case .stopAndSendDictation:
            Button {
                Task {
                    let transcript = await voice.stopAndTranscribe(readCurrentDraft: { botVoiceSnapshot }, onCommit: commitTranscript)
                    guard ComposerDictationButtons.shouldSendAfterStop(
                        transcript: transcript,
                        phaseAfter: voice.state.phase,
                        canSend: viewModel.canSubmit
                    ) else { return }
                    viewModel.sendWithComposerTriggers()
                }
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 34, height: 34)
                    .background(palette.primary.color, in: Circle())
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Stop and send")
        case .hiddenDuringDictation:
            EmptyView()
        case .liveVoice(_, let enabled):
            Button {
                if !staticLayout {
                    isComposerFocused = false
                    viewModel.presentLiveVoice()
                }
            } label: {
                Image(systemName: "waveform")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 34, height: 34)
                    .background(palette.primary.color, in: Circle())
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .disabled(!enabled)
            .opacity(enabled ? 1 : 0.35)
            .accessibilityLabel(viewModel.isLiveVoicePresented ? "Open live voice" : "Start live voice")
        case .send(let enabled):
            Button {
                viewModel.sendWithComposerTriggers()
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 34, height: 34)
                    .background(palette.primary.color, in: Circle())
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.plain)
            .disabled(!enabled)
            .opacity(enabled ? 1 : 0.35)
            .accessibilityLabel("Send message")
        }
    }
}

/// RN ComposerAttachmentStrip: 72pt tiles with a remove button on each.
struct GoatBotAttachmentStrip: View {
    @Environment(\.goatPalette) private var palette
    let attachments: [ComposerAttachmentItem]
    let staticLayout: Bool
    let onRemove: (String) -> Void

    var body: some View {
        Group {
            if staticLayout {
                tiles
            } else {
                ScrollView(.horizontal, showsIndicators: false) { tiles }
                    .frame(height: GoatBotFullMetrics.attachmentTile)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private var tiles: some View {
        HStack(spacing: 10) {
            ForEach(attachments) { item in
                ZStack(alignment: .topTrailing) {
                    tile(item)
                    Button {
                        onRemove(item.id)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(GoatHexColor(hex: 0xFFFFFF).color)
                            .frame(width: GoatBotFullMetrics.attachmentRemove, height: GoatBotFullMetrics.attachmentRemove)
                            .background(Color.black.opacity(0.55), in: Circle())
                    }
                    .buttonStyle(.plain)
                    .padding(4)
                    .accessibilityLabel(GoatBotChatCopy.removeAttachment(item.fileName))
                }
            }
        }
    }

    @ViewBuilder
    private func tile(_ item: ComposerAttachmentItem) -> some View {
        let shape = RoundedRectangle(cornerRadius: GoatBotFullMetrics.attachmentRadius, style: .continuous)
        if item.mimeType.hasPrefix("image/"), let image = GoatBotLocalImage.load(item.localURI) {
            image
                .resizable()
                .scaledToFill()
                .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
                .clipShape(shape)
                .accessibilityLabel("Open \(item.fileName)")
        } else if DraftAttachmentMediaMIME.isVideo(mimeType: item.mimeType, fileName: item.fileName, localURI: item.localURI) {
            VStack(spacing: 4) {
                Image(systemName: "play.rectangle.fill")
                    .font(.system(size: 22))
                    .foregroundStyle(palette.iconMuted.color)
                Text(item.fileName)
                    .font(.caption2)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .padding(.horizontal, 4)
            }
            .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
            .background(palette.groupedCard.color, in: shape)
            .accessibilityLabel("Open \(item.fileName)")
        } else {
            VStack(spacing: 4) {
                Image(systemName: "doc")
                    .font(.system(size: 22))
                    .foregroundStyle(palette.iconMuted.color)
                Text(item.fileName)
                    .font(.caption2)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .padding(.horizontal, 4)
            }
            .frame(width: GoatBotFullMetrics.attachmentTile, height: GoatBotFullMetrics.attachmentTile)
            .background(palette.groupedCard.color, in: shape)
            .accessibilityLabel("Open \(item.fileName)")
        }
    }
}

enum GoatBotLocalImage {
    static func load(_ uri: String) -> Image? {
        guard let url = URL(string: uri), let data = try? Data(contentsOf: url) else { return nil }
        #if canImport(UIKit)
        return UIImage(data: data).map { Image(uiImage: $0) }
        #elseif canImport(AppKit)
        return NSImage(data: data).map { Image(nsImage: $0) }
        #else
        return nil
        #endif
    }
}

#if os(iOS)
/// The system camera for Take Photo; returns a JPEG or nil when cancelled.
struct GoatBotCameraPicker: UIViewControllerRepresentable {
    let onFinish: (Data?) -> Void

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(onFinish: onFinish) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let onFinish: (Data?) -> Void

        init(onFinish: @escaping (Data?) -> Void) { self.onFinish = onFinish }

        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            let image = info[.originalImage] as? UIImage
            onFinish(image?.jpegData(compressionQuality: 0.9))
            picker.dismiss(animated: true)
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            onFinish(nil)
            picker.dismiss(animated: true)
        }
    }
}
#endif

