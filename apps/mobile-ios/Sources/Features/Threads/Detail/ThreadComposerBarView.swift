import SwiftUI
import UniformTypeIdentifiers

/// Full composer bar with RN-exact floating `27pt` capsule, single-identity 1-row compact -> 2-row expanded layout,
/// monochrome `+` attachment trigger, quiet bottom rail phrase, solid monochrome Send/Stop CTA,
/// `@`/`/` autocomplete, and offline outbox queueing.
public struct ThreadComposerBarView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.liveVoiceRootHostID) var voiceRootHostID
    @Bindable public var viewModel: ThreadDetailViewModel
    public let onMessageSent: () -> Void
    /// Destinations outside the composer go out as closures until the shell route table lands (coordinator ruling);
    /// a nil closure omits its row instead of showing a dead one.
    private let onOpenMediaStudio: (() -> Void)?
    private let onOpenStatus: (() -> Void)?
    private let onOpenBoard: (() -> Void)?
    private let onFork: (() -> Void)?
    private let onClear: (() -> Void)?
    /// Opens the side chat child a /side or /btw command started (navigator route once the trunk has #6525).
    private let onOpenSideChat: ((ThreadSummary) -> Void)?
    @State private var isFileImporterPresented: Bool = false
    @State private var isPhotoPickerPresented: Bool = false
    @State private var isCameraPresented: Bool = false
    @State private var cameraRefusal: ComposerCameraRefusal?
    @State private var attachmentLimitAlert: ComposerAlert?
    @State private var measuredEditorHeight: CGFloat = 0
    @State private var cursorUTF16: Int = 0
    @State private var cursorRequest: Int?
    /// What the person chose for the last send. The key warning goes on with it.
    @State var lastSendAction = ComposerSendAction.primary
    @State private var externalMutationRevision: UInt64 = 0
    @State private var draftOriginTracker = ComposerDraftOriginTracker()
    @State private var skillCatalog = ComposerSkillCatalogController()
    /// Records the next dictation of this composer; `voice` is the one to show.
    @State private var nextVoice: VoiceInputViewModel
    /// Used only without a root voice overlay (see `liveVoiceOverlayMount`): they end with this composer.
    @State private var ownLiveVoiceStore = ThreadLiveVoiceSessionStore()
    @State private var ownDictationStore = GlobalVoiceInputStore()
    @State var voiceComposerID = UUID()
    @State private var wrappedCompactLatchLength: Int?
    #if !os(iOS)
    @FocusState private var isMacEditorFocused: Bool
    #endif

    public init(
        viewModel: ThreadDetailViewModel,
        onOpenMediaStudio: (() -> Void)? = nil,
        onOpenStatus: (() -> Void)? = nil,
        onOpenBoard: (() -> Void)? = nil,
        onFork: (() -> Void)? = nil,
        onClear: (() -> Void)? = nil,
        voiceInput: VoiceInputViewModel? = nil,
        onOpenSideChat: ((ThreadSummary) -> Void)? = nil,
        onMessageSent: @escaping () -> Void
    ) {
        self.onOpenSideChat = onOpenSideChat
        self.viewModel = viewModel
        _nextVoice = State(initialValue: voiceInput ?? ComposerDictationEngine.makeVoiceInput())
        self.onOpenMediaStudio = onOpenMediaStudio
        self.onOpenStatus = onOpenStatus
        self.onOpenBoard = onOpenBoard
        self.onFork = onFork
        self.onClear = onClear
        self.onMessageSent = onMessageSent
    }

    var liveVoiceStore: ThreadLiveVoiceSessionStore { voiceRootHostID == nil ? ownLiveVoiceStore : .shared }
    var dictationStore: GlobalVoiceInputStore { voiceRootHostID == nil ? ownDictationStore : .shared }

    var voice: VoiceInputViewModel { dictationStore.voiceInput(for: viewModel.draftKey) ?? nextVoice }

    var isThreadLoaded: Bool {
        if case .loaded = viewModel.loadState { return true }
        return false
    }

    /// The thread's environment: the scope the view model was opened with, else the loaded summary's machine.
    private var threadEnvironmentID: String? {
        if let machineID = viewModel.machineID { return machineID }
        if case .loaded(let detail) = viewModel.loadState { return detail.summary.machineID }
        return nil
    }

    private var mediaStudioAction: (() -> Void)? {
        ComposerMediaStudioEntry.action(explicit: onOpenMediaStudio, navigator: navigator, environmentID: threadEnvironmentID)
    }

    var capsuleStyle: ComposerCapsuleStyle {
        ComposerCapsuleStyle.resolved(for: palette)
    }

    private var layoutMode: ComposerCapsuleLayoutMode {
        ComposerCapsuleLayoutMode.resolve(
            isMultilineDraft: viewModel.isMultilineDraft,
            hasStagedAttachments: showsAttachmentStrip,
            hasWrappedCompactLine: wrappedCompactLatchLength != nil
        )
    }

    private var showsAttachmentStrip: Bool {
        !viewModel.composerAttachments.isEmpty || !viewModel.pendingAttachmentImports.isEmpty
    }

    private var threadProviderID: String? {
        if case .loaded(let detail) = viewModel.loadState {
            return detail.summary.providerID
        }
        return nil
    }

    private var resolvedModelOption: ComposerModelOption? {
        ComposerModelOption.resolve(
            in: viewModel.availableModels,
            modelID: viewModel.composerConfig.modelID,
            providerInstanceID: viewModel.composerConfig.providerInstanceID,
            fallbackProviderID: threadProviderID
        )
    }

    private var railPhrase: ComposerRailPhrase {
        let config = viewModel.composerConfig
        let model = resolvedModelOption
        return ComposerRailPhrase(
            config: config,
            descriptors: model?.optionDescriptors ?? [],
            supportsEffort: model?.supportsReasoningEffort ?? true,
            providerLabel: model?.providerLabel ?? config.providerInstanceID ?? threadProviderID,
            model: model,
            models: viewModel.availableModels
        )
    }

    public var body: some View {
        ComposerGlassContainer(material: ComposerCapsuleMaterial.current(reduceTransparency: reduceTransparency)) {
            composerStack
        }
        .padding(.horizontal, ComposerCapsuleStyle.horizontalScreenInset)
        .padding(.top, 8)
        .padding(.bottom, 10)
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
        .modifier(ComposerModelAvailabilityWatch(viewModel: viewModel))
        .alert(
            viewModel.resumeFailureTitle ?? "",
            isPresented: Binding(
                get: { viewModel.resumeFailureTitle != nil },
                set: { if !$0 { viewModel.dismissResumeFailure() } }
            )
        ) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) {}
        } message: {
            Text(viewModel.sendErrorMessage ?? "")
        }
        .alert(
            viewModel.sideChatAlert?.title ?? "",
            isPresented: Binding(
                get: { viewModel.sideChatAlert != nil },
                set: { if !$0 { viewModel.dismissSideChatAlert() } }
            )
        ) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) {}
        } message: {
            Text(viewModel.sideChatAlert?.message ?? "")
        }
        .onChange(of: viewModel.openedSideChat?.id) { _, childID in
            guard childID != nil, let child = viewModel.openedSideChat else { return }
            onOpenSideChat?(child)
            viewModel.consumeOpenedSideChat()
        }
        .onAppear { viewModel.canOpenSideChat = onOpenSideChat != nil }
        .onDisappear {
            ComposerDraftLifecycle.handleComposerDisappear(store: viewModel.draftStore)
        }
        .onChange(of: scenePhase) { _, phase in
            if let store = viewModel.draftStore {
                ComposerDraftLifecycle.handleScenePhaseChange(phase, store: store)
            }
        }
        .onChange(of: viewModel.composerText) { _, newDraft in
            updateWrapLatch(draftLength: newDraft.count, editorHeight: measuredEditorHeight)
            if !draftOriginTracker.consumeEditorEmitIfMatching(newDraft) {
                externalMutationRevision &+= 1
            }
        }
        .onChange(of: viewModel.isSending) { _, isSending in
            // Covers synchronous Send clear even if SwiftUI coalesces `"" -> typed -> ""` before `.onChange(of: composerText)`.
            if isSending {
                draftOriginTracker.resetPending()
                externalMutationRevision &+= 1
            }
        }
        .onChange(of: viewModel.editingQueuedEntry?.id) { _, _ in
            draftOriginTracker.resetPending()
            externalMutationRevision &+= 1
        }
        .onChange(of: viewModel.composerFocusRequest?.id) { _, requestID in
            if requestID != nil {
                draftOriginTracker.resetPending()
                externalMutationRevision &+= 1
            }
        }
        .modifier(ComposerSecretSupport(viewModel: viewModel) { send(lastSendAction) })
        .modifier(
            ComposerAttachmentPickers(
                viewModel: viewModel,
                isPhotoPickerPresented: $isPhotoPickerPresented,
                isCameraPresented: $isCameraPresented,
                isFileImporterPresented: $isFileImporterPresented,
                cameraRefusal: $cameraRefusal,
                attachmentLimitAlert: $attachmentLimitAlert
            )
        )
        .modifier(
            ThreadLiveVoicePresentationModifier(
                store: liveVoiceStore,
                presenterID: voiceComposerID,
                ownsLifecycle: voiceRootHostID == nil,
                boundThreadID: voiceRootHostID == nil ? viewModel.threadID : nil,
                // Only the root overlay can show this call over another thread.
                onOpenThread: nil
            )
        )
        .modifier(
            ComposerDictationPresence(
                store: dictationStore,
                composerID: voiceComposerID,
                ownerKey: viewModel.draftKey,
                draft: dictationDraft,
                isShown: !viewModel.isComposerSlotHidden
            )
        )
    }

    /// The caret for `@` and `/` detection: the UITextView selection on iOS, the end of the draft for macOS TextField.
    private var composerCursor: Int {
        #if os(iOS)
        min(cursorUTF16, (viewModel.composerText as NSString).length)
        #else
        (viewModel.composerText as NSString).length
        #endif
    }

    private var attachmentMenuItems: [ComposerAttachmentMenuModel.Item] {
        let model = resolvedModelOption
        let descriptors = model?.optionDescriptors ?? []
        var context = ComposerAttachmentMenuModel.Context(
            fileAttachments: viewModel.attachmentCapabilities.fileAttachments,
            isDraft: false,
            hasMediaStudio: mediaStudioAction != nil,
            offersPersistence: ComposerProviderOptions.showsPersistence(descriptors),
            persistenceEnabled: ComposerProviderOptions.isPersistent(
                descriptors: descriptors,
                selections: viewModel.composerConfig.optionSelections
            )
        )
        context.offersSecret = !viewModel.isDemoMode
        return ComposerAttachmentMenuModel.items(context)
    }

    private func handleAttachmentAction(_ action: ComposerAttachmentAction) {
        switch action {
        case .photoLibrary:
            switch ComposerAttachmentMenuModel.photoLibraryPresentation(staged: viewModel.attachmentSlotsInUse) {
            case .present:
                // Defer presentation by one turn so SwiftUI's Menu UIContextMenuInteraction finishes
                // dismissing before presenting PHPickerViewController (prevents dropped re-opens on iOS).
                Task { @MainActor in
                    await Task.yield()
                    isPhotoPickerPresented = true
                }
            case .atLimit(let alert):
                attachmentLimitAlert = alert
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
        case .secret:
            ComposerSecretState.shared.addSheetScope = viewModel.draftKey
        case .mediaStudio:
            mediaStudioAction?()
        case .persistence:
            let model = resolvedModelOption
            let next = ComposerAttachmentMenuModel.togglingPersistence(
                viewModel.composerConfig,
                descriptors: model?.optionDescriptors ?? []
            )
            Task { await viewModel.updateComposerConfiguration(next) }
        }
    }

    private var composerStack: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let error = viewModel.sendErrorMessage ?? viewModel.draftPersistenceError {
                Text(error)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 6)
            }

            ComposerConnectionNoticeView(
                connection: viewModel.connection,
                liveReconnectStartedAt: viewModel.liveReconnectStartedAt
            )
            if viewModel.isSelectedModelUnavailable {
                ComposerModelUnavailableNotice {
                    ComposerPickerNavigation.open(for: viewModel, navigator: navigator)
                }
            }
            ComposerDictationStatusRow(voice: voice)
            if voiceRootHostID == nil {
                ThreadLiveVoicePillView(store: liveVoiceStore)
            }
            if viewModel.editingQueuedEntry != nil {
                HStack(spacing: 8) {
                    Image(systemName: "pencil")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(GoatL10n.sourceText("Editing queued message"))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    Spacer(minLength: 0)
                    Button(GoatL10n.sourceText("Cancel")) {
                        viewModel.cancelEditingQueuedMessage()
                        draftOriginTracker.resetPending()
                        externalMutationRevision &+= 1
                    }
                    .font(GoatTokens.Typography.caption.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Cancel editing queued message"))
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                ComposerQueuedEditAttachmentsView(viewModel: viewModel)
                    .id(viewModel.editingQueuedEntry?.id)
            }
            if viewModel.awaitingQuestionAnswer && !viewModel.isComposerSlotHidden && !viewModel.draftText.isEmpty {
                Text(GoatL10n.sourceText("Answer the question above before sending feedback."))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            ThreadPromptSuggestionChipView(
                environmentID: viewModel.resolvedComposerEnvironmentID,
                threadID: viewModel.threadID,
                isIdle: viewModel.runState.phase == .idle && !viewModel.isStreamingActive && !viewModel.isSending,
                needsYou: viewModel.hasOpenApproval || viewModel.hasOpenUserInputRequest || viewModel.awaitingQuestionAnswer,
                isPlanMode: ComposerPlanMode.isEnabled && viewModel.composerConfig.interactionMode == .plan,
                isDraftEmpty: viewModel.draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && viewModel.attachmentSlotsInUse == 0
            ) { suggestedText in
                draftOriginTracker.resetPending()
                viewModel.draftText = suggestedText
                externalMutationRevision &+= 1
                let end = (suggestedText as NSString).length
                cursorUTF16 = end
                cursorRequest = end
            }

            // Without an animation: the capsule, the text in it and the messages above take their new places in one frame.
            composerCapsule
        }
        // The '$', '@' and '/' menus float above the composer, out of its layout (RN ComposerPopoverAnchor.tsx:16-23).
        .composerFloatingMenus {
            ComposerSkillMenu(
                viewModel: viewModel,
                catalog: skillCatalog,
                cursorUTF16: composerCursor
            ) { text, cursor in
                draftOriginTracker.resetPending()
                let caret = viewModel.applyComposerText(text, cursorUTF16: cursor)
                externalMutationRevision &+= 1
                cursorUTF16 = caret
                cursorRequest = caret
            }
            .id(viewModel.threadID)

            ComposerMentionMenu(
                viewModel: viewModel,
                skillCatalog: skillCatalog,
                cursorUTF16: composerCursor
            ) { text, cursor in
                draftOriginTracker.resetPending()
                let caret = viewModel.applyComposerText(text, cursorUTF16: cursor)
                externalMutationRevision &+= 1
                cursorUTF16 = caret
                cursorRequest = caret
            }
            .id(viewModel.threadID)

            ComposerPullRequestMenu(viewModel: viewModel, cursorUTF16: composerCursor) { text, cursor in
                draftOriginTracker.resetPending()
                let caret = viewModel.applyComposerText(text, cursorUTF16: cursor)
                externalMutationRevision &+= 1
                cursorUTF16 = caret
                cursorRequest = caret
            }
            .id(viewModel.threadID)

            ComposerSlashMenu(
                viewModel: viewModel,
                skillCatalog: skillCatalog,
                cursorUTF16: composerCursor,
                onOpenStatus: onOpenStatus,
                onOpenBoard: onOpenBoard,
                onFork: onFork,
                onClear: onClear
            ) { cursor in
                draftOriginTracker.resetPending()
                externalMutationRevision &+= 1
                cursorUTF16 = cursor
                cursorRequest = cursor
            }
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

    private var composerCapsule: some View {
        let style = capsuleStyle
        let isExpanded = layoutMode == .expandedTwoRow

        // Picked references stand in the text itself. Only what the text leaves out is a chip.
        let contextChips = ComposerReviewComments.chips(in: viewModel.draftText)
        return VStack(alignment: .leading, spacing: 0) {
            if let quote = viewModel.shownComposerQuote {
                GoatComposerQuoteView(quote: quote, onClose: viewModel.canQuoteReply ? { viewModel.removeComposerQuote() } : nil)
            }
            if !contextChips.isEmpty {
                ComposerContextChipsStripView(chips: contextChips) { chip in
                    draftOriginTracker.resetPending()
                    viewModel.removeComposerChip(chip)
                    externalMutationRevision &+= 1
                    let clamped = min(cursorUTF16, (viewModel.composerText as NSString).length)
                    cursorUTF16 = clamped
                    cursorRequest = clamped
                }
            }
            ComposerSecretChipStrip(viewModel: viewModel)
            if showsAttachmentStrip {
                stagedAttachmentsStrip
            }

            ComposerCapsuleLayout(
                isExpanded: isExpanded,
                hasStagedAttachments: showsAttachmentStrip
            ) {
                attachmentButton
                plainComposerField
                modelPickerTrigger(isExpanded: isExpanded)
                HStack(spacing: 0) {
                    ComposerDictationControl(
                        voice: voice,
                        isOffered: !viewModel.isDemoMode,
                        onStart: startDictation,
                        onConfirm: finishDictation,
                        onCancel: { Task { await dictationStore.cancel() } }
                    )
                    .disabled(liveVoiceStore.isSessionActive || dictationStore.isBusy(outside: viewModel.draftKey))
                    switch ComposerActionSlot.resolve(
                        trailing: viewModel.trailingControl,
                        dictation: ComposerDictationButtons.resolve(state: voice.state, isAvailable: voice.isAvailable)
                    ) {
                    case .trailing:
                        trailingActionButton
                    case .stopAndSend:
                        stopAndSendButton
                    case .hidden:
                        EmptyView()
                    }
                }
            }
        }
        .padding(.vertical, ComposerCapsuleStyle.verticalPadding)
        .modifier(
            ComposerCapsuleGlassBackground(
                style: style,
                material: ComposerCapsuleMaterial.current(reduceTransparency: reduceTransparency)
            )
        )
    }

    @ViewBuilder
    private var plainComposerField: some View {
        #if os(iOS)
        ComposerQuietEditor(shownText: viewModel.composerText, owner: ObjectIdentifier(viewModel), editor: ComposerTextEditor(
            text: Binding(
                get: { viewModel.composerText },
                set: { next in
                    draftOriginTracker.recordEditorEmit(next)
                    if !next.isEmpty && !viewModel.isRestoringDraft {
                        ThreadPromptSuggestionStore.shared.dismiss(
                            environmentID: viewModel.resolvedComposerEnvironmentID,
                            threadID: viewModel.threadID
                        )
                    }
                    viewModel.composerText = next
                }
            ),
            placeholder: viewModel.composerPlaceholder,
            textColor: UIColor(palette.foreground.color),
            placeholderColor: UIColor(palette.iconMuted.color),
            tintColor: UIColor(palette.focus.color),
            enterBehavior: viewModel.preferences.enterBehavior,
            onSelectionChange: { offset in
                if cursorUTF16 != offset { cursorUTF16 = offset }
            },
            cursorRequest: cursorRequest,
            onCursorApplied: { cursorRequest = nil },
            focusRequest: viewModel.composerFocusRequest,
            onFocusApplied: { viewModel.consumeComposerFocusRequest(id: $0) },
            blurRequests: viewModel.composerBlurRequests,
            externalMutationRevision: externalMutationRevision,
            tracksExternalMutations: true,
            acceptsInput: !viewModel.isComposerSlotHidden,
            onPasteImages: { payloads in
                viewModel.stageComposerPastedImages(payloads)
            },
            onPasteText: { viewModel.handlePastedText($0, selectionLength: $1) },
            mentionRanges: { viewModel.mentionRanges(inShown: $0) },
            onSubmit: { alternate in
                guard viewModel.canSendDraft else { return }
                send(alternate ? .alternate : .primary)
            }
        ))
        .equatable()
        .frame(maxWidth: .infinity, alignment: .leading)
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
            text: Binding(
                get: { viewModel.composerText },
                set: { next in
                    if !next.isEmpty && !viewModel.isRestoringDraft {
                        ThreadPromptSuggestionStore.shared.dismiss(
                            environmentID: viewModel.resolvedComposerEnvironmentID,
                            threadID: viewModel.threadID
                        )
                    }
                    viewModel.composerText = next
                }
            ),
            prompt: Text(viewModel.composerPlaceholder).foregroundStyle(palette.iconMuted.color),
            axis: .vertical
        )
        .textFieldStyle(.plain)
        .lineLimit(1...6)
        .font(.system(size: 16, weight: .regular))
        .foregroundStyle(palette.foreground.color)
        .tint(palette.focus.color)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .focused($isMacEditorFocused)
        .onChange(of: viewModel.composerFocusRequest) { _, request in
            guard let request else { return }
            isMacEditorFocused = true
            viewModel.consumeComposerFocusRequest(id: request.id)
        }
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.height
        } action: { _, newHeight in
            measuredEditorHeight = newHeight
            updateWrapLatch(draftLength: viewModel.composerText.count, editorHeight: newHeight)
        }
        .accessibilityLabel(viewModel.composerPlaceholder)
        #endif
    }

    /// Bound to the view model, so the transcript still lands in this draft after the composer is gone. A visible
    /// editor picks the change up through `onChange(of: viewModel.composerText)`.
    private var dictationDraft: VoiceDraftEndpoint {
        let viewModel = viewModel
        return VoiceDraftEndpoint(
            read: {
                let count = viewModel.composerText.count
                return VoiceDraftSnapshot(
                    ownerKey: viewModel.draftKey,
                    text: viewModel.composerText,
                    selectionStart: count,
                    selectionEnd: count,
                    revision: 0
                )
            },
            commit: { text, _ in viewModel.composerText = text }
        )
    }

    private func startDictation() {
        let title: String? = if case .loaded(let detail) = viewModel.loadState { detail.summary.title } else { nil }
        let recording = voice
        // The recording belongs to this draft from now on; another thread shown here starts with a fresh one.
        if recording === nextVoice { nextVoice = ComposerDictationEngine.makeVoiceInput() }
        Task {
            await dictationStore.start(recording, ownerKey: viewModel.draftKey, label: title ?? GoatL10n.sourceText("Draft"), hostID: voiceRootHostID)
        }
    }

    private func finishDictation() {
        Task { await dictationStore.finish() }
    }

    private var attachmentButton: some View {
        ComposerAttachmentMenu(
            items: attachmentMenuItems,
            // A queued message can take no new files (`edit_queued` replaces its text only).
            isLocked: viewModel.isSending || !isThreadLoaded || viewModel.editingQueuedEntry != nil,
            onSelect: handleAttachmentAction
        )
    }

    private func modelPickerTrigger(isExpanded: Bool) -> some View {
        Button {
            ComposerPickerNavigation.open(for: viewModel, navigator: navigator)
        } label: {
            ComposerRailPhraseView(phrase: railPhrase, isExpanded: isExpanded)
        }
        .buttonStyle(.plain)
        // The picker edits the loaded thread's settings; before load there is nothing to edit.
        .disabled(!isThreadLoaded)
        .opacity(isThreadLoaded ? 1 : 0.5)
        .accessibilityLabel(railPhrase.accessibilityLabel)
        .accessibilityHint(GoatL10n.sourceText("Opens model, effort and runtime settings"))
    }

    @ViewBuilder
    private var stagedAttachmentsStrip: some View {
        let hasVideo = viewModel.stagedAttachments.contains {
            DraftAttachmentMediaMIME.isVideo(mimeType: $0.mimeType, fileName: $0.fileName, localURI: $0.localURI)
        }
        if hasVideo {
            ComposerMediaAwareAttachmentStripView(attachments: viewModel.stagedAttachments, imports: viewModel.pendingAttachmentImports) { id in
                viewModel.removeStagedAttachment(id: id)
            } onCancelImport: { viewModel.attachmentImports.cancel($0) } onPreview: { viewModel.previewComposerAttachment(id: $0) }
            .composerAttachmentPreview(viewModel.attachmentPreview)
        } else {
            ComposerAttachmentStripView(attachments: viewModel.stagedAttachments, imports: viewModel.pendingAttachmentImports) { id in
                viewModel.removeStagedAttachment(id: id)
            } onCancelImport: { viewModel.attachmentImports.cancel($0) } onPreview: { viewModel.previewComposerAttachment(id: $0) }
            .composerAttachmentPreview(viewModel.attachmentPreview)
        }
    }
}
