import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit)
import UIKit
#endif

/// Floating composer capsule for `NewTaskDraftScreen`, reusing `ComposerCapsuleStyle`, `ComposerCapsuleLayout`,
/// `ComposerTextEditor`, `ComposerRailPhraseView`, `OpaqueComposerActionButtonStyle`, and `ComposerAttachmentMenu`.
struct NewTaskDraftComposer: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Bindable var viewModel: NewTaskDraftViewModel
    let onNavigate: (GoatRoute) -> Void

    @State private var isPhotoPickerPresented = false
    @State private var isCameraPresented = false
    @State private var isFileImporterPresented = false
    @State private var cameraRefusal: ComposerCameraRefusal?
    @State private var measuredEditorHeight: CGFloat = 0
    @State private var wrappedCompactLatchLength: Int?
    @State private var cursorUTF16: Int = 0
    @State private var cursorRequest: Int?
    @State private var externalMutationRevision: UInt64 = 0
    @State private var draftOriginTracker = ComposerDraftOriginTracker()
    /// Records the next dictation of this composer. `voice` is the one to show.
    @State private var nextVoice: VoiceInputViewModel = ComposerDictationEngine.makeVoiceInput()
    @Environment(\.liveVoiceRootHostID) private var voiceRootHostID
    /// Used only without a root voice overlay, where nothing else would show an open microphone.
    @State private var ownDictationStore = GlobalVoiceInputStore()
    @State private var voiceComposerID = UUID()

    private var dictationStore: GlobalVoiceInputStore { voiceRootHostID == nil ? ownDictationStore : .shared }
    private var dictationOwnerKey: String { "new-task:" + viewModel.draftId }
    private var voice: VoiceInputViewModel { dictationStore.voiceInput(for: dictationOwnerKey) ?? nextVoice }

    private var composerCursor: Int {
        #if os(iOS)
        min(cursorUTF16, (viewModel.composerText as NSString).length)
        #else
        (viewModel.composerText as NSString).length
        #endif
    }

    /// Matches RN `NewTaskDraftScreen`: allows videos alongside photos whenever attachment import is enabled.
    static func allowsVideoSelection(for viewModel: NewTaskDraftViewModel) -> Bool {
        viewModel.supportsAttachmentImport
    }

    private var capsuleStyle: ComposerCapsuleStyle {
        ComposerCapsuleStyle.resolved(for: palette)
    }

    private var layoutMode: ComposerCapsuleLayoutMode {
        ComposerCapsuleLayoutMode.resolve(
            isMultilineDraft: viewModel.isMultilineDraft,
            hasStagedAttachments: !viewModel.draftAttachments.isEmpty,
            hasWrappedCompactLine: wrappedCompactLatchLength != nil
        )
    }

    private var railPhrase: ComposerRailPhrase {
        let config = viewModel.configuration ?? ComposerConfiguration()
        let model = ComposerModelOption.resolve(
            in: viewModel.availableModels,
            modelID: config.modelID,
            providerInstanceID: config.providerInstanceID
        )
        return ComposerRailPhrase(
            config: config,
            descriptors: model?.optionDescriptors ?? [],
            supportsEffort: model?.supportsReasoningEffort ?? true,
            providerLabel: model?.providerLabel ?? config.providerInstanceID,
            model: model,
            models: viewModel.availableModels
        )
    }

    var body: some View {
        let style = capsuleStyle
        let isExpanded = layoutMode == .expandedTwoRow
        let material = ComposerCapsuleMaterial.current(reduceTransparency: reduceTransparency)

        ComposerGlassContainer(material: material) {
            VStack(alignment: .leading, spacing: 6) {
                ComposerDictationStatusRow(voice: voice)

                VStack(alignment: .leading, spacing: 0) {
                    if !viewModel.draftAttachments.isEmpty {
                        NewTaskDraftAttachmentChips(
                            attachments: viewModel.draftAttachments,
                            isLocked: viewModel.isInteractionLocked,
                            onOpen: { openAttachment(id: $0) },
                            onRetry: { viewModel.retry(attachmentId: $0) },
                            onRemove: { viewModel.removeAttachment(id: $0) }
                        )
                        .composerAttachmentPreview(viewModel.attachmentPreview)
                    }

                    ComposerCapsuleLayout(
                        isExpanded: isExpanded,
                        hasStagedAttachments: !viewModel.draftAttachments.isEmpty
                    ) {
                        leadingAttachmentSlot
                        draftTextEditor
                        modelRailButton(isExpanded: isExpanded)
                        trailingControlsSlot
                    }
                }
                .padding(.vertical, ComposerCapsuleStyle.verticalPadding)
                .modifier(ComposerCapsuleGlassBackground(style: style, material: material))
                .animation(.snappy(duration: 0.18), value: layoutMode)
            }
            .composerFloatingMenus {
                NewTaskComposerFloatingMenus(
                    viewModel: viewModel,
                    cursorUTF16: composerCursor,
                    onNavigate: onNavigate
                ) { nextText, nextCursor in
                    draftOriginTracker.resetPending()
                    let caret = viewModel.applyComposerText(nextText, cursorUTF16: nextCursor)
                    externalMutationRevision &+= 1
                    cursorUTF16 = caret
                    cursorRequest = caret
                }
            }
            .modifier(ComposerDictationPresence(
                store: dictationStore,
                composerID: voiceComposerID,
                ownerKey: dictationOwnerKey,
                draft: dictationDraft,
                isShown: true
            ))
        }
        .onChange(of: viewModel.composerText) { _, nextText in
            updateWrapLatch(draftLength: nextText.count, editorHeight: measuredEditorHeight)
            if !draftOriginTracker.consumeEditorEmitIfMatching(nextText) {
                externalMutationRevision &+= 1
            }
        }
        .onChange(of: viewModel.isSubmitting) { _, submitting in
            if submitting {
                draftOriginTracker.resetPending()
                externalMutationRevision &+= 1
            }
        }
        .modifier(SecretTextWarning(
            scope: viewModel.secretScope, text: { viewModel.text },
            onHide: { viewModel.text = ComposerSecretScanner.replacingSecrets(in: viewModel.text) { $0.suggestedName } },
            onSend: { Task { await viewModel.send() } }
        ))
        .ownsKeyboard()
        .modifier(
            NewTaskDraftAttachmentPickers(
                viewModel: viewModel,
                isPhotoPickerPresented: $isPhotoPickerPresented,
                isCameraPresented: $isCameraPresented,
                isFileImporterPresented: $isFileImporterPresented,
                cameraRefusal: $cameraRefusal
            )
        )
    }

    @ViewBuilder
    private var leadingAttachmentSlot: some View {
        if viewModel.supportsAttachmentImport {
            ComposerAttachmentMenu(
                items: NewTaskDraftPresentation.draftAttachmentMenuItems(),
                isLocked: viewModel.isInteractionLocked,
                onSelect: handleAttachmentAction
            )
        } else {
            // Preserves ComposerCapsuleLayout's 4-subview contract while aligning the editor to 14pt leading padding.
            Color.clear
                .frame(width: 12, height: ComposerCapsuleStyle.compactRowHeight)
                .accessibilityHidden(true)
        }
    }

    @ViewBuilder
    private var draftTextEditor: some View {
        #if os(iOS)
        ComposerTextEditor(
            text: Binding(
                get: { viewModel.composerText },
                set: { next in
                    draftOriginTracker.recordEditorEmit(next)
                    viewModel.composerText = next
                }
            ),
            placeholder: GoatL10n.sourceText("Ask anything"),
            textColor: UIColor(palette.foreground.color),
            placeholderColor: UIColor(palette.iconMuted.color),
            tintColor: UIColor(palette.focus.color),
            enterBehavior: ComposerPreferences.load().enterBehavior,
            onSelectionChange: { offset in
                if cursorUTF16 != offset { cursorUTF16 = offset }
            },
            cursorRequest: cursorRequest,
            onCursorApplied: { cursorRequest = nil },
            externalMutationRevision: externalMutationRevision,
            tracksExternalMutations: true,
            onPasteImages: { payloads in
                viewModel.attachPastedImages(payloads)
            },
            onSubmit: { _ in
                guard viewModel.canSend else { return }
                Task { await viewModel.send() }
            }
        )
        .frame(maxWidth: .infinity, alignment: .leading)
        .disabled(viewModel.isInteractionLocked)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.height
        } action: { _, newHeight in
            guard abs(measuredEditorHeight - newHeight) > 0.5 else { return }
            measuredEditorHeight = newHeight
            updateWrapLatch(draftLength: viewModel.composerText.count, editorHeight: newHeight)
        }
        #else
        TextField(
            "",
            text: $viewModel.composerText,
            prompt: Text(GoatL10n.sourceText("Ask anything")).foregroundStyle(palette.iconMuted.color),
            axis: .vertical
        )
        .textFieldStyle(.plain)
        .lineLimit(1...6)
        .font(.system(size: 16, weight: .regular))
        .foregroundStyle(palette.foreground.color)
        .tint(palette.focus.color)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .disabled(viewModel.isInteractionLocked)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.height
        } action: { _, newHeight in
            measuredEditorHeight = newHeight
            updateWrapLatch(draftLength: viewModel.composerText.count, editorHeight: newHeight)
        }
        .accessibilityLabel(GoatL10n.sourceText("Ask anything"))
        #endif
    }

    private func modelRailButton(isExpanded: Bool) -> some View {
        Button {
            onNavigate(.newTaskThreadSettings)
        } label: {
            ComposerRailPhraseView(phrase: railPhrase, isExpanded: isExpanded)
        }
        .buttonStyle(.plain)
        .disabled(viewModel.isInteractionLocked)
        .opacity(viewModel.isInteractionLocked ? 0.5 : 1)
        .accessibilityLabel(railPhrase.accessibilityLabel)
        .accessibilityHint(GoatL10n.sourceText("Opens model, effort and runtime settings"))
    }

    private var trailingControlsSlot: some View {
        let dictationButtons = ComposerDictationButtons.resolve(state: voice.state, isAvailable: voice.isAvailable)
        return HStack(spacing: 0) {
            ComposerDictationControl(
                voice: voice,
                onStart: startDictation,
                onConfirm: finishDictation,
                onCancel: { Task { await dictationStore.cancel() } }
            )
            .disabled(viewModel.isInteractionLocked)
            .opacity(viewModel.isInteractionLocked ? 0.5 : 1)

            if dictationButtons.showsSend {
                sendButton
            } else if dictationButtons.showsStopAndSend {
                stopAndSendButton
            }
        }
    }

    /// Bound to the draft's model, so the words still land in this draft after the screen is gone. On screen the caret
    /// decides where they go and follows them.
    private var dictationDraft: VoiceDraftEndpoint {
        let viewModel = viewModel
        let owner = dictationOwnerKey
        let store = dictationStore
        return VoiceDraftEndpoint(
            read: {
                let cursor = store.isShown(owner) ? composerCursor : (viewModel.composerText as NSString).length
                return NewTaskDictationCaret.snapshot(owner: owner, text: viewModel.composerText, cursorUTF16: cursor)
            },
            commit: { text, cursor in
                guard store.isShown(owner) else { return viewModel.composerText = text }
                commitTranscript(text, NewTaskDictationCaret.utf16Offset(in: text, afterCharacters: cursor))
            }
        )
    }

    private func commitTranscript(_ text: String, _ cursor: Int) {
        draftOriginTracker.resetPending()
        viewModel.composerText = text
        externalMutationRevision &+= 1
        cursorUTF16 = cursor
        cursorRequest = cursor
    }

    private func startDictation() {
        let recording = voice
        // The recording belongs to this draft from now on. Another draft shown here starts with a fresh one.
        if recording === nextVoice { nextVoice = ComposerDictationEngine.makeVoiceInput() }
        let label = GoatL10n.sourceText("New task")
        Task { await dictationStore.start(recording, ownerKey: dictationOwnerKey, label: label, hostID: voiceRootHostID) }
    }

    private func finishDictation() {
        Task { await dictationStore.finish() }
    }

    private var stopAndSendButton: some View {
        let style = capsuleStyle
        return Button {
            Task {
                let transcript = await dictationStore.finish()
                guard ComposerDictationButtons.shouldSendAfterStop(
                    transcript: transcript,
                    phaseAfter: voice.state.phase,
                    canSend: viewModel.canSend
                ) else { return }
                await viewModel.send()
            }
        } label: {
            ZStack {
                Circle()
                    .fill(style.sendEnabledBackground.color)
                    .frame(
                        width: ComposerCapsuleStyle.actionCircleSize,
                        height: ComposerCapsuleStyle.actionCircleSize
                    )
                Image(systemName: "arrow.up")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(style.sendEnabledForeground.color)
            }
            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(OpaqueComposerActionButtonStyle())
        .accessibilityLabel(GoatL10n.sourceText("Stop and send"))
    }

    private var sendButton: some View {
        let style = capsuleStyle
        let enabled = viewModel.canSend
        let a11yLabel = NewTaskDraftPresentation.sendButtonAccessibilityLabel(
            sendBlockReason: viewModel.sendBlockReason,
            isDeliveryDeferred: viewModel.isDeliveryDeferred
        )

        return Button {
            Task { await viewModel.send() }
        } label: {
            ZStack {
                Circle()
                    .fill((enabled ? style.sendEnabledBackground : style.sendDisabledBackground).color)
                    .frame(
                        width: ComposerCapsuleStyle.actionCircleSize,
                        height: ComposerCapsuleStyle.actionCircleSize
                    )
                Image(systemName: viewModel.isDeliveryDeferred ? ComposerSendIcon.trayAndArrowUp.rawValue : ComposerSendIcon.arrowUp.rawValue)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle((enabled ? style.sendEnabledForeground : style.sendDisabledForeground).color)
            }
            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(OpaqueComposerActionButtonStyle())
        .disabled(!enabled)
        .accessibilityLabel(a11yLabel)
    }

    func openAttachment(id: String) {
        guard !viewModel.isInteractionLocked else { return }
        // Photos and videos open the full-screen viewer; other files keep their attachment screen (ZIP, paste inline).
        if viewModel.previewDraftMedia(id: id) { return }
        onNavigate(.newTaskAttachment(attachmentId: id))
    }

    private func handleAttachmentAction(_ action: ComposerAttachmentAction) {
        switch action {
        case .photoLibrary:
            // Defer presentation by one turn so SwiftUI's Menu UIContextMenuInteraction finishes
            // dismissing before presenting PHPickerViewController (matches ThreadComposerBarView).
            Task { @MainActor in
                await Task.yield()
                isPhotoPickerPresented = true
            }
        case .takePhoto:
            Task {
                if let refusal = await ComposerAttachmentPickers.cameraRefusalBeforePresenting() {
                    cameraRefusal = refusal
                } else {
                    isCameraPresented = true
                }
            }
        case .chooseFiles:
            isFileImporterPresented = true
        // A key needs a thread whose agent can ask for it, so a new task does not offer one.
        case .secret, .mediaStudio, .persistence:
            break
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
}

extension NewTaskDraftViewModel {
    /// Attaches pasted images with the thread composer's limits (`ComposerClipboardPastePolicy`) and this draft's count.
    func attachPastedImages(_ payloads: [ComposerPastedImagePayload]) {
        guard !payloads.isEmpty, !isInteractionLocked else { return }
        func refuse(_ message: String) { alert = NewTaskDraftAlert(title: GoatL10n.sourceText("Could not attach image"), message: message) }
        guard supportsAttachmentImport else { return refuse(GoatL10n.sourceText("Connect a machine to attach images.")) }
        let limit = ComposerClipboardPastePolicy.maxImageBytes
        let fitting = payloads.filter { !$0.wasOversized && !$0.data.isEmpty && $0.data.count <= limit }
        let oversized = payloads.filter { $0.wasOversized || $0.data.count > limit }.count
        let slots = min(max(0, maxAttachments - attachments.count), ComposerClipboardPastePolicy.maxImagesPerPaste)
        if oversized > 0 {
            refuse(ComposerClipboardPastePolicy.oversizedErrorMessage(count: oversized))
        } else if fitting.count > slots {
            refuse(slots == 0
                ? GoatL10n.sourceText("Remove attachments until there are fewer than \(maxAttachments).")
                : GoatL10n.sourceText("Only the first \(slots) pasted images were attached."))
        }
        let accepted = Array(fitting.prefix(slots))
        guard !accepted.isEmpty else { return }
        let ids = accepted.map { _ in makeID() }
        let draftId = draftId
        flow.addPastedImages(draftId: draftId) { [weak self] in
            let written = await Task.detached(priority: .userInitiated) {
                Result { try zip(accepted, ids).map { try Self.writePastedImage($0, id: $1) } }
            }.value
            // A draft discarded meanwhile stays gone.
            guard let self, self.flow.store.record(draftId) != nil else { return }
            switch written {
            case .success(let items): self.attachments += items.prefix(max(0, self.maxAttachments - self.attachments.count))
            case .failure(let error): self.alert = NewTaskDraftAlert(title: GoatL10n.sourceText("Could not attach image"), message: error.localizedDescription)
            }
        }
    }

    private nonisolated static func writePastedImage(_ payload: ComposerPastedImagePayload, id: String) throws -> ComposerAttachmentItem {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("goat-newtask-picks", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let ext = payload.fileExtension.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let image = try ComposerImageFit.sendable(
            payload.data, name: "pasted-image-\(id.prefix(8)).\(ext.isEmpty ? "png" : ext)", mimeType: payload.mimeType
        )
        let url = folder.appendingPathComponent("\(id)-\(image.name)")
        try image.data.write(to: url, options: .atomic)
        return ComposerAttachmentItem(
            id: "att-\(id)", fileName: image.name, mimeType: image.mimeType,
            sizeLabel: StorageCacheBreakdown.formatBytes(Int64(image.data.count)), localURI: url.absoluteString
        )
    }
}

private struct NewTaskDraftAttachmentPickers: ViewModifier {
    @Bindable var viewModel: NewTaskDraftViewModel
    @Binding var isPhotoPickerPresented: Bool
    @Binding var isCameraPresented: Bool
    @Binding var isFileImporterPresented: Bool
    @Binding var cameraRefusal: ComposerCameraRefusal?
    @State private var photoSelection: [PhotosPickerItem] = []

    private var remainingSlots: Int {
        max(0, viewModel.maxAttachments - viewModel.attachments.count)
    }

    private var allowsVideos: Bool {
        NewTaskDraftComposer.allowsVideoSelection(for: viewModel)
    }

    func body(content: Content) -> some View {
        let base = content
            .fileImporter(
                isPresented: $isFileImporterPresented,
                allowedContentTypes: [.item],
                allowsMultipleSelection: true
            ) { result in
                switch result {
                case .success(let urls):
                    viewModel.importPickedFileURLs(urls)
                case .failure(let error):
                    viewModel.alert = NewTaskDraftAlert(
                        title: GoatL10n.sourceText("Could not attach file"),
                        message: error.localizedDescription
                    )
                }
            }
            .alert(
                cameraRefusal?.title ?? "",
                isPresented: Binding(get: { cameraRefusal != nil }, set: { if !$0 { cameraRefusal = nil } }),
                presenting: cameraRefusal
            ) { refusal in
                if refusal.offersSettings {
                    Button(GoatL10n.sourceText("Cancel"), role: .cancel) {}
                    Button(GoatL10n.sourceText("Open Settings")) { ComposerAttachmentPickers.openSettings() }
                } else {
                    Button(GoatL10n.sourceText("OK"), role: .cancel) {}
                }
            } message: { refusal in
                Text(refusal.message)
            }

        #if os(iOS)
        base
            .sheet(isPresented: $isPhotoPickerPresented) {
                ComposerPhotoLibraryPicker(
                    selectionLimit: max(1, remainingSlots),
                    includesVideos: allowsVideos
                ) { results in
                    isPhotoPickerPresented = false
                    guard !results.isEmpty else { return }
                    viewModel.flow.addPastedImages(draftId: viewModel.draftId) { await importPickerResults(results) }
                }
                .ignoresSafeArea()
            }
            .fullScreenCover(isPresented: $isCameraPresented) {
                ComposerCameraPicker { data in
                    isCameraPresented = false
                    guard let data else { return }
                    viewModel.importPickedData(data, fileExtension: "jpg")
                }
                .ignoresSafeArea()
            }
        #else
        base
            .photosPicker(
                isPresented: $isPhotoPickerPresented,
                selection: $photoSelection,
                maxSelectionCount: max(1, remainingSlots),
                matching: allowsVideos ? .any(of: [.images, .videos]) : .images
            )
            .onChange(of: photoSelection) { _, picked in
                guard !picked.isEmpty else { return }
                photoSelection = []
                viewModel.flow.addPastedImages(draftId: viewModel.draftId) { await importPhotos(picked) }
            }
        #endif
    }

    #if os(iOS)
    private func importPickerResults(_ results: [PHPickerResult]) async {
        let capped = Array(results.prefix(max(0, remainingSlots)))
        var pickedURLs: [URL] = []
        for result in capped {
            do {
                if let url = try await ComposerAttachmentPickers.copyPickerItemToTemp(result.itemProvider) {
                    pickedURLs.append(url)
                }
            } catch {
                viewModel.alert = NewTaskDraftAlert(
                    title: GoatL10n.sourceText("Could not attach file"),
                    message: error.localizedDescription
                )
            }
        }
        if !pickedURLs.isEmpty {
            viewModel.importPickedFileURLs(pickedURLs)
        }
    }
    #endif

    private func importPhotos(_ items: [PhotosPickerItem]) async {
        for item in items {
            do {
                guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                let contentType = item.supportedContentTypes.first
                let isVideo = DraftAttachmentMediaMIME.isPickedVideoContentTypes(item.supportedContentTypes)
                let ext = DraftAttachmentMediaMIME.preferredFileExtension(
                    forMimeType: contentType?.preferredMIMEType,
                    isVideoHint: isVideo,
                    existingExtension: contentType?.preferredFilenameExtension ?? ""
                )
                viewModel.importPickedData(data, fileExtension: ext)
            } catch {
                viewModel.alert = NewTaskDraftAlert(
                    title: GoatL10n.sourceText("Could not attach file"),
                    message: error.localizedDescription
                )
            }
        }
    }
}
