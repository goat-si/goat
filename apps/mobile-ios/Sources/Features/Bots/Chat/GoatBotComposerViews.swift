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
    @Environment(\.locale) private var locale
    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable var viewModel: GoatBotFullViewModel
    /// Headless renders draw the placeholder text instead of a live text field.
    let staticLayout: Bool
    /// Takes a typed "yes" or "no" for the approval card on screen; nil sends every draft as a message.
    var chatApproval: GoatBotChatApprovalController? = nil

    @State private var showsPhotos = false
    @State private var photoSelection: [PhotosPickerItem] = []
    @State private var showsFiles = false
    @State private var showsCamera = false
    @State private var cameraGeneration = 0
    @State private var measuredFieldHeight: CGFloat = 0
    @State private var wrappedCompactLatchLength: Int?
    /// Records the next dictation of this composer. `voice` is the one to show.
    @State private var nextVoice: VoiceInputViewModel = ComposerDictationEngine.makeVoiceInput()
    @Environment(\.liveVoiceRootHostID) private var voiceRootHostID
    /// Used only without a root voice overlay, where nothing else would show an open microphone.
    @State private var ownDictationStore = GlobalVoiceInputStore()
    @State private var voiceComposerID = UUID()
    #if os(iOS)
    @State private var focusRequest: ComposerFocusRequest?
    @State private var focusRequestID: UInt64 = 0
    @State private var blurRequests = 0
    #else
    @FocusState private var isComposerFocused: Bool
    #endif

    /// Matches RN & `NewTaskDraftComposer`: allows videos alongside photos whenever attachments are accepted.
    static func allowsVideoSelection(for viewModel: GoatBotFullViewModel) -> Bool {
        viewModel.bot?.acceptsAttachments == true
    }

    private var title: String { viewModel.bot?.name ?? "" }

    private var dictationStore: GlobalVoiceInputStore { voiceRootHostID == nil ? ownDictationStore : .shared }
    private var voice: VoiceInputViewModel { dictationStore.voiceInput(for: viewModel.dictationOwnerKey) ?? nextVoice }
    private var isInCall: Bool { voiceRootHostID != nil && ThreadLiveVoiceSessionStore.shared.isSessionActive }

    private var layoutMode: GoatBotComposerLayoutMode {
        GoatBotComposerLayoutMode.resolve(
            text: viewModel.shownComposerText,
            hasAttachments: !viewModel.attachments.isEmpty,
            hasWrappedCompactLine: wrappedCompactLatchLength != nil
        )
    }

    var body: some View {
        VStack(spacing: 6) {
            suggestionMenu
            if !staticLayout {
                if let deferred = viewModel.deferredProviderSwitch {
                    GoatBotDeferredSwitchBanner(
                        info: deferred,
                        mayStop: viewModel.chatCanSend,
                        isStopping: viewModel.stopPending,
                        onSwitchNow: { Task { await viewModel.switchNowFromDeferredSwitch() } }
                    )
                    .padding(.horizontal, 12)
                }
                GoatBotTargetChipView(
                    target: viewModel.addressedBotTarget,
                    unknownHandle: viewModel.unknownBotHandle,
                    isAmbiguousHandle: viewModel.isAmbiguousBotHandle,
                    bot: viewModel.addressedBot,
                    refusedCommandTarget: viewModel.refusedBotCommandTarget,
                    loadAvatar: viewModel.loadAvatar,
                    onClear: { viewModel.clearAddressedBotTarget() }
                )
                .padding(.horizontal, 12)
                GoatBotQueuedEditStrip(viewModel: viewModel)
                ComposerDictationStatusRow(voice: voice)
                    .padding(.horizontal, 12)
                if let chatApproval { GoatBotChatApprovalRow(approval: chatApproval, viewModel: viewModel) }
            }
            composerCapsule
                // The box keeps its height; the menu above it gives way (P11O-06).
                .fixedSize(horizontal: false, vertical: true)
        }
        .onChange(of: viewModel.shownComposerText) { _, nextText in
            updateWrapLatch(draftLength: nextText.count, editorHeight: measuredFieldHeight)
        }
        .onChange(of: viewModel.composerFocusRequestRevision) { _, _ in
            guard !staticLayout, viewModel.chatCanCompose else { return }
            setComposerFocused(true)
        }
        .onAppear { if !staticLayout { viewModel.takeDictatedDraft() } }
        .modifier(ComposerDictationPresence(
            store: dictationStore,
            composerID: voiceComposerID,
            ownerKey: viewModel.dictationOwnerKey,
            draft: viewModel.dictationEndpoint { [dictationStore] in dictationStore.isShown($0) },
            isShown: !staticLayout
        ))
    }

    private func setComposerFocused(_ focused: Bool) {
        #if os(iOS)
        if focused {
            focusRequestID &+= 1
            focusRequest = ComposerFocusRequest(id: focusRequestID, selection: .end)
        } else {
            blurRequests += 1
        }
        #else
        isComposerFocused = focused
        #endif
    }

    private func submit() { submit(followUp: nil) }

    private func submit(followUp: ComposerFollowUpBehavior?) {
        if let chatApproval, followUp == nil, viewModel.queuedEdit == nil { chatApproval.submit(viewModel) } else { viewModel.sendWithComposerTriggers(followUp: followUp) }
    }

    /// Dictation owns the draft while it listens or writes it.
    private var dictationOwnsDraft: Bool {
        [.preparing, .recording, .transcribing].contains(voice.state.phase)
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
            Text(viewModel.composerText.isEmpty ? GoatBotChatCopy.placeholder(title, locale: copyLocale) : viewModel.shownComposerText)
                .font(.body)
                .foregroundStyle(viewModel.composerText.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            #if os(iOS)
            GoatBotComposerEditor(
                viewModel: viewModel,
                placeholder: GoatBotChatCopy.placeholder(title, locale: copyLocale),
                focusRequest: $focusRequest,
                blurRequests: blurRequests,
                takesPaste: !dictationOwnsDraft,
                onHeightChange: { newHeight in
                    measuredFieldHeight = newHeight
                    updateWrapLatch(draftLength: viewModel.shownComposerText.count, editorHeight: newHeight)
                },
                onSubmit: submit
            )
            #else
            TextField(GoatBotChatCopy.placeholder(title, locale: copyLocale), text: $viewModel.shownComposerText, axis: .vertical)
                .font(.body)
                .lineLimit(1...6)
                .foregroundStyle(palette.foreground.color)
                .focused($isComposerFocused)
                .disabled(!viewModel.chatCanCompose)
                .padding(.vertical, 8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { newHeight in
                    measuredFieldHeight = newHeight
                    updateWrapLatch(draftLength: viewModel.shownComposerText.count, editorHeight: newHeight)
                }
            #endif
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
                    Label(item == .newRoutine ? GoatBotHomeL10n.newRoutine(locale: copyLocale) : item.title, systemImage: item.symbolName)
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
                        message: BotL10n.failedToRead(name, copyLocale),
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
        let label = modelText.flatMap { $0.isEmpty ? nil : BotL10n.chooseModelCurrent($0, copyLocale) } ?? BotL10n.chooseModel(copyLocale)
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
        .accessibilityHint(BotL10n.choosesModel(copyLocale))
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
            let dictationDisabled = !viewModel.chatCanSend || isInCall
                || dictationStore.isBusy(outside: viewModel.dictationOwnerKey)
            ComposerDictationControl(
                voice: voice,
                onStart: startDictation,
                onConfirm: finishDictation,
                onCancel: { Task { await dictationStore.cancel() } }
            )
            .disabled(dictationDisabled)
            .opacity(dictationDisabled ? 0.45 : 1)
        }
    }

    private func startDictation() {
        let recording = voice
        // The recording belongs to this chat from now on. Another chat shown here starts with a fresh one.
        if recording === nextVoice { nextVoice = ComposerDictationEngine.makeVoiceInput() }
        Task { await dictationStore.start(recording, ownerKey: viewModel.dictationOwnerKey, label: title, hostID: voiceRootHostID) }
    }

    private func finishDictation() {
        Task { await dictationStore.finish() }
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
            dictationPhase: dictationStore.isBusy ? .recording : voice.state.phase
        )
        switch resolvedAction {
        case .stop:
            let stopStyle = ComposerCapsuleStyle.resolved(for: palette)
            Button {
                Task { await viewModel.stop() }
            } label: {
                Image(systemName: "stop.fill")
                    .font(.system(size: 13, weight: .bold))
                    .foregroundStyle(stopStyle.stopForeground.color)
                    .frame(width: 34, height: 34)
                    .background(
                        (viewModel.stopState == .stopping ? stopStyle.stopPendingBackground : stopStyle.stopBackground).color,
                        in: Circle()
                    )
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(OpaqueComposerActionButtonStyle())
            .disabled(viewModel.stopState == .stopping)
            .accessibilityLabel(viewModel.stopState == .stopping ? GoatBotChatCopy.stopping(title, locale: copyLocale) : GoatBotChatCopy.stop(title, locale: copyLocale))
        case .stopAndSendDictation:
            Button {
                Task {
                    let transcript = await dictationStore.finish()
                    guard ComposerDictationButtons.shouldSendAfterStop(
                        transcript: transcript,
                        phaseAfter: voice.state.phase,
                        canSend: viewModel.canSubmit
                    ) else { return }
                    submit()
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
            .accessibilityLabel(BotL10n.stopAndSend(copyLocale))
        case .hiddenDuringDictation:
            EmptyView()
        case .liveVoice(_, let enabled):
            Button {
                if !staticLayout {
                    setComposerFocused(false)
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
            .accessibilityLabel(isInCall ? BotL10n.openLiveVoice(copyLocale) : BotL10n.startLiveVoice(copyLocale))
        case .send(let enabled):
            GoatBotSendButton(
                enabled: enabled, followUp: viewModel.followUp, action: submit, choose: { submit(followUp: $0) }
            )
        }
    }
}
