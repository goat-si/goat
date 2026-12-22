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
    @Environment(\.liveVoiceRootHostID) private var voiceRootHostID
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
    @State private var externalMutationRevision: UInt64 = 0
    @State private var draftOriginTracker = ComposerDraftOriginTracker()
    @State private var skillCatalog = ComposerSkillCatalogController()
    /// Records the next dictation of this composer; `voice` is the one to show.
    @State private var nextVoice: VoiceInputViewModel
    /// Used only without a root voice overlay (see `liveVoiceOverlayMount`): they end with this composer.
    @State private var ownLiveVoiceStore = ThreadLiveVoiceSessionStore()
    @State private var ownDictationStore = GlobalVoiceInputStore()
    @State private var voiceComposerID = UUID()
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

    private var liveVoiceStore: ThreadLiveVoiceSessionStore { voiceRootHostID == nil ? ownLiveVoiceStore : .shared }
    private var dictationStore: GlobalVoiceInputStore { voiceRootHostID == nil ? ownDictationStore : .shared }

    private var voice: VoiceInputViewModel { dictationStore.voiceInput(for: viewModel.draftKey) ?? nextVoice }

    private var isThreadLoaded: Bool {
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

    private var capsuleStyle: ComposerCapsuleStyle {
        ComposerCapsuleStyle.resolved(for: palette)
    }

    private var layoutMode: ComposerCapsuleLayoutMode {
        ComposerCapsuleLayoutMode.resolve(
            isMultilineDraft: viewModel.isMultilineDraft,
            hasStagedAttachments: !viewModel.stagedAttachments.isEmpty,
            hasWrappedCompactLine: wrappedCompactLatchLength != nil
        )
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
            providerLabel: model?.providerLabel ?? config.providerInstanceID ?? threadProviderID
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
        .alert(
            viewModel.resumeFailureTitle ?? "",
            isPresented: Binding(
                get: { viewModel.resumeFailureTitle != nil },
                set: { if !$0 { viewModel.dismissResumeFailure() } }
            )
        ) {
            Button("OK", role: .cancel) {}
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
            Button("OK", role: .cancel) {}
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
        .onChange(of: viewModel.draftText) { _, newDraft in
            updateWrapLatch(draftLength: newDraft.count, editorHeight: measuredEditorHeight)
            if !draftOriginTracker.consumeEditorEmitIfMatching(newDraft) {
                externalMutationRevision &+= 1
            }
        }
        .onChange(of: viewModel.isSending) { _, isSending in
            // Covers synchronous Send clear even if SwiftUI coalesces `"" -> typed -> ""` before `.onChange(of: draftText)`.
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
        min(cursorUTF16, (viewModel.draftText as NSString).length)
        #else
        (viewModel.draftText as NSString).length
        #endif
    }

    private var attachmentMenuItems: [ComposerAttachmentMenuModel.Item] {
        let model = resolvedModelOption
        let descriptors = model?.optionDescriptors ?? []
        return ComposerAttachmentMenuModel.items(
            ComposerAttachmentMenuModel.Context(
                fileAttachments: viewModel.attachmentCapabilities.fileAttachments,
                isDraft: false,
                hasMediaStudio: mediaStudioAction != nil,
                offersPersistence: ComposerProviderOptions.showsPersistence(descriptors),
                persistenceEnabled: ComposerProviderOptions.isPersistent(
                    descriptors: descriptors,
                    selections: viewModel.composerConfig.optionSelections
                )
            )
        )
    }

    private func handleAttachmentAction(_ action: ComposerAttachmentAction) {
        switch action {
        case .photoLibrary:
            switch ComposerAttachmentMenuModel.photoLibraryPresentation(staged: viewModel.stagedAttachments.count) {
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
            ComposerDictationStatusRow(voice: voice)
            if voiceRootHostID == nil {
                ThreadLiveVoicePillView(store: liveVoiceStore)
            }
            if viewModel.editingQueuedEntry != nil {
                HStack(spacing: 8) {
                    Image(systemName: "pencil")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text("Editing queued message")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    Spacer(minLength: 0)
                    Button("Cancel") {
                        viewModel.cancelEditingQueuedMessage()
                        draftOriginTracker.resetPending()
                        externalMutationRevision &+= 1
                    }
                    .font(GoatTokens.Typography.caption.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .accessibilityLabel("Cancel editing queued message")
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }
            if viewModel.awaitingQuestionAnswer && !viewModel.isComposerSlotHidden && !viewModel.draftText.isEmpty {
                Text("Answer the question above before sending feedback.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            ThreadPromptSuggestionChipView(
                environmentID: viewModel.resolvedComposerEnvironmentID,
                threadID: viewModel.threadID,
                isIdle: viewModel.runState.phase == .idle && !viewModel.isStreamingActive && !viewModel.isSending,
                needsYou: viewModel.hasOpenApproval || viewModel.hasOpenUserInputRequest || viewModel.awaitingQuestionAnswer,
                isPlanMode: ComposerPlanMode.isEnabled && viewModel.composerConfig.interactionMode == .plan,
                isDraftEmpty: viewModel.draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && viewModel.stagedAttachments.isEmpty
            ) { suggestedText in
                draftOriginTracker.resetPending()
                viewModel.draftText = suggestedText
                externalMutationRevision &+= 1
                let end = (suggestedText as NSString).length
                cursorUTF16 = end
                cursorRequest = end
            }

            ThreadContextUsageMeterView(viewModel: viewModel)
            composerCapsule
                .animation(.snappy(duration: 0.18), value: layoutMode)
        }
        // The '$', '@' and '/' menus float above the composer, out of its layout (RN ComposerPopoverAnchor.tsx:16-23).
        .composerFloatingMenus {
            ComposerSkillMenu(
                viewModel: viewModel,
                catalog: skillCatalog,
                cursorUTF16: composerCursor
            ) { text, cursor in
                draftOriginTracker.resetPending()
                viewModel.draftText = text
                externalMutationRevision &+= 1
                cursorUTF16 = cursor
                cursorRequest = cursor
            }
            .id(viewModel.threadID)

            ComposerMentionMenu(
                viewModel: viewModel,
                skillCatalog: skillCatalog,
                cursorUTF16: composerCursor
            ) { text, cursor in
                draftOriginTracker.resetPending()
                viewModel.draftText = text
                externalMutationRevision &+= 1
                cursorUTF16 = cursor
                cursorRequest = cursor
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

        let contextChips = ComposerContextSerializer.extractChips(from: viewModel.draftText)
        return VStack(alignment: .leading, spacing: 0) {
            if !contextChips.isEmpty {
                ComposerContextChipsStripView(chips: contextChips) { chip in
                    let next = ComposerContextSerializer.removingChip(chip, from: viewModel.draftText)
                    draftOriginTracker.resetPending()
                    viewModel.draftText = next
                    externalMutationRevision &+= 1
                    let clamped = min(cursorUTF16, (next as NSString).length)
                    cursorUTF16 = clamped
                    cursorRequest = clamped
                }
            }
            if !viewModel.stagedAttachments.isEmpty {
                stagedAttachmentsStrip
            }

            ComposerCapsuleLayout(
                isExpanded: isExpanded,
                hasStagedAttachments: !viewModel.stagedAttachments.isEmpty
            ) {
                attachmentButton
                plainComposerField
                modelPickerTrigger(iconOnly: !isExpanded)
                HStack(spacing: 0) {
                    ComposerDictationControl(
                        voice: voice,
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
        ComposerTextEditor(
            text: Binding(
                get: { viewModel.draftText },
                set: { next in
                    draftOriginTracker.recordEditorEmit(next)
                    if !next.isEmpty && !viewModel.isRestoringDraft {
                        ThreadPromptSuggestionStore.shared.dismiss(
                            environmentID: viewModel.resolvedComposerEnvironmentID,
                            threadID: viewModel.threadID
                        )
                    }
                    viewModel.draftText = next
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
                viewModel.stagePastedImages(payloads)
            },
            onSubmit: { alternate in
                guard viewModel.canSendDraft else { return }
                send(alternate ? .alternate : .primary)
            }
        )
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.height
        } action: { _, newHeight in
            guard abs(measuredEditorHeight - newHeight) > 0.5 else { return }
            measuredEditorHeight = newHeight
            updateWrapLatch(draftLength: viewModel.draftText.count, editorHeight: newHeight)
        }
        #else
        TextField(
            "",
            text: Binding(
                get: { viewModel.draftText },
                set: { next in
                    if !next.isEmpty && !viewModel.isRestoringDraft {
                        ThreadPromptSuggestionStore.shared.dismiss(
                            environmentID: viewModel.resolvedComposerEnvironmentID,
                            threadID: viewModel.threadID
                        )
                    }
                    viewModel.draftText = next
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
            updateWrapLatch(draftLength: viewModel.draftText.count, editorHeight: newHeight)
        }
        .accessibilityLabel(viewModel.composerPlaceholder)
        #endif
    }

    /// Bound to the view model, so the transcript still lands in this draft after the composer is gone. A visible
    /// editor picks the change up through `onChange(of: viewModel.draftText)`.
    private var dictationDraft: VoiceDraftEndpoint {
        let viewModel = viewModel
        return VoiceDraftEndpoint(
            read: {
                let count = viewModel.draftText.count
                return VoiceDraftSnapshot(
                    ownerKey: viewModel.draftKey,
                    text: viewModel.draftText,
                    selectionStart: count,
                    selectionEnd: count,
                    revision: 0
                )
            },
            commit: { text, _ in viewModel.draftText = text }
        )
    }

    private func startDictation() {
        let title: String? = if case .loaded(let detail) = viewModel.loadState { detail.summary.title } else { nil }
        let recording = voice
        // The recording belongs to this draft from now on; another thread shown here starts with a fresh one.
        if recording === nextVoice { nextVoice = ComposerDictationEngine.makeVoiceInput() }
        Task {
            await dictationStore.start(recording, ownerKey: viewModel.draftKey, label: title ?? "Draft", hostID: voiceRootHostID)
        }
    }

    private func finishDictation() {
        Task { await dictationStore.finish() }
    }

    /// While recording the send control becomes arrow.up "Stop and send": transcribe, then send
    /// (RN `ThreadComposer.tsx:1171-1177`, `controller.ts:420-437`).
    private var stopAndSendButton: some View {
        let style = capsuleStyle
        return Button {
            Task {
                let transcript = await dictationStore.finish()
                guard ComposerDictationButtons.shouldSendAfterStop(
                    transcript: transcript,
                    phaseAfter: voice.state.phase,
                    canSend: viewModel.canSendDraft
                ) else { return }
                if await viewModel.sendDraft(action: .primary) { onMessageSent() }
            }
        } label: {
            actionCircle(
                fill: style.sendEnabledBackground,
                systemName: "arrow.up",
                symbolColor: style.sendEnabledForeground
            )
        }
        .buttonStyle(OpaqueComposerActionButtonStyle())
        .accessibilityLabel("Stop and send")
    }

    private func send(_ action: ComposerSendAction) {
        Task {
            // RN follows the end and closes the keyboard only after a send went out (ThreadDetailScreen.tsx:1295-1333).
            if await viewModel.sendDraft(action: action) { onMessageSent() }
        }
    }

    private var attachmentButton: some View {
        ComposerAttachmentMenu(
            items: attachmentMenuItems,
            isLocked: viewModel.isSending || !isThreadLoaded,
            onSelect: handleAttachmentAction
        )
    }

    private func modelPickerTrigger(iconOnly: Bool) -> some View {
        Button {
            ComposerPickerNavigation.open(for: viewModel, navigator: navigator)
        } label: {
            ComposerRailPhraseView(phrase: railPhrase, iconOnly: iconOnly)
        }
        .buttonStyle(.plain)
        // The picker edits the loaded thread's settings; before load there is nothing to edit.
        .disabled(!isThreadLoaded)
        .opacity(isThreadLoaded ? 1 : 0.5)
        .accessibilityLabel(railPhrase.accessibilityLabel)
        .accessibilityHint("Opens model, effort and runtime settings")
    }

    /// Stop, then Resume, then Send / Steer / Queue (RN `ThreadComposer.tsx:1049-1091`). While a turn runs the
    /// long-press menu offers the other follow-up (RN `SendActionButton.tsx:6-55`).
    @ViewBuilder
    private var trailingActionButton: some View {
        let style = capsuleStyle
        switch viewModel.trailingControl {
        case .stop(let accessibilityLabel):
            Button {
                Task { await viewModel.stopActiveRun() }
            } label: {
                actionCircle(
                    fill: viewModel.isStoppingRun ? style.stopPendingBackground : style.stopBackground,
                    systemName: "stop.fill",
                    symbolColor: style.stopForeground
                )
            }
            .buttonStyle(OpaqueComposerActionButtonStyle())
            .disabled(viewModel.isStoppingRun)
            .accessibilityLabel(accessibilityLabel)
        case .resume:
            Button {
                Task { await viewModel.resumeThread() }
            } label: {
                actionCircle(
                    fill: viewModel.isResuming ? style.sendDisabledBackground : style.sendEnabledBackground,
                    systemName: "play",
                    symbolColor: viewModel.isResuming ? style.sendDisabledForeground : style.sendEnabledForeground
                )
            }
            .buttonStyle(OpaqueComposerActionButtonStyle())
            .disabled(viewModel.isResuming)
            .accessibilityLabel(ComposerTrailingControl.resumeAccessibilityLabel)
        case .send(let presentation):
            let loadedDetail: ThreadDetailSnapshot? = {
                if case .loaded(let detail) = viewModel.loadState { return detail }
                return nil
            }()
            let liveEntry = ThreadLiveVoiceEntryPolicy.resolve(
                threadID: viewModel.threadID,
                machineID: viewModel.machineID,
                loadedMachineID: loadedDetail?.summary.machineID,
                threadTitle: loadedDetail?.summary.title,
                draftText: viewModel.draftText,
                hasStagedAttachments: !viewModel.stagedAttachments.isEmpty,
                isEditingQueuedMessage: viewModel.editingQueuedEntry != nil,
                isThreadLoaded: isThreadLoaded,
                isSending: viewModel.isSending,
                isDictationBusy: voice.state.blocksSubmission || dictationStore.isBusy,
                connection: viewModel.connection,
                isMachineOffline: viewModel.isMachineOffline,
                isStagingAttachments: viewModel.isStagingAttachments,
                awaitingQuestionAnswer: viewModel.awaitingQuestionAnswer,
                isSessionActive: liveVoiceStore.isSessionActive
            )
            switch liveEntry {
            case .liveVoice(let target, let liveEnabled, let isSessionActive):
                ThreadLiveVoiceEntryButton(
                    enabled: liveEnabled,
                    isSessionActive: isSessionActive
                ) {
                    viewModel.requestComposerBlur()
                    viewModel.requestKeyboardDismissal()
                    liveVoiceStore.openOrResume(
                        target: target,
                        computerName: loadedDetail?.summary.machineName,
                        client: viewModel.client as? any GoatCoreLiveVoiceProviding,
                        presenterID: voiceRootHostID ?? voiceComposerID
                    )
                }
            case .standardSend:
                let enabled = viewModel.canSendDraft
                Button {
                    send(.primary)
                } label: {
                    actionCircle(
                        fill: enabled ? style.sendEnabledBackground : style.sendDisabledBackground,
                        systemName: presentation.icon.rawValue,
                        symbolColor: enabled ? style.sendEnabledForeground : style.sendDisabledForeground
                    )
                }
                .buttonStyle(OpaqueComposerActionButtonStyle())
                .disabled(!enabled)
                .accessibilityLabel(presentation.label)
                .accessibilityHint(presentation.offersFollowUpChoice && enabled ? (presentation.menuAccessibilityLabel ?? "") : "")
                .contextMenu {
                    if presentation.offersFollowUpChoice && enabled {
                        ForEach(presentation.longPressItems) { item in
                            Button {
                                send(.followUp(item.behavior))
                            } label: {
                                if item.isCurrent {
                                    Label(item.title, systemImage: "checkmark")
                                } else {
                                    Text(item.title)
                                }
                                Text(item.subtitle)
                            }
                        }
                    }
                }
            }
        }
    }

    private func actionCircle(fill: GoatHexColor, systemName: String, symbolColor: GoatHexColor) -> some View {
        ZStack {
            Circle()
                .fill(fill.color)
                .frame(width: ComposerCapsuleStyle.actionCircleSize, height: ComposerCapsuleStyle.actionCircleSize)
            Image(systemName: systemName)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(symbolColor.color)
        }
        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private var stagedAttachmentsStrip: some View {
        let hasVideo = viewModel.stagedAttachments.contains {
            DraftAttachmentMediaMIME.isVideo(mimeType: $0.mimeType, fileName: $0.fileName, localURI: $0.localURI)
        }
        if hasVideo {
            ComposerMediaAwareAttachmentStripView(attachments: viewModel.stagedAttachments) { id in
                viewModel.removeStagedAttachment(id: id)
            }
        } else {
            ComposerAttachmentStripView(attachments: viewModel.stagedAttachments) { id in
                viewModel.removeStagedAttachment(id: id)
            }
        }
    }
}
