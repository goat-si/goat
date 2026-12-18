import SwiftUI
import UniformTypeIdentifiers

/// Live `@mention` and `/slash` autocomplete sheet/panel docked above the composer.
public struct ComposerAutocompletePanel: View {
    @Environment(\.goatPalette) private var palette
    public let items: [ComposerAutocompleteItem]
    public let onSelect: (ComposerAutocompleteItem) -> Void

    public init(
        items: [ComposerAutocompleteItem],
        onSelect: @escaping (ComposerAutocompleteItem) -> Void
    ) {
        self.items = items
        self.onSelect = onSelect
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(items) { item in
                Button {
                    onSelect(item)
                } label: {
                    HStack(spacing: 10) {
                        Image(systemName: item.sfSymbol)
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(item.title)
                                .font(GoatTokens.Typography.pill)
                                .foregroundStyle(palette.foreground.color)
                            Text(item.subtitle)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                        Spacer()
                    }
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if item.id != items.last?.id {
                    Divider().overlay(palette.border.color)
                }
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// Offline / queued outbox strip exposing Retry and Cancel actions per queued message.
public struct ThreadOutboxStripView: View {
    @Environment(\.goatPalette) private var palette
    public let entries: [OutboxMessageEntry]
    public let onRetry: (String) -> Void
    public let onCancel: (String) -> Void

    public init(
        entries: [OutboxMessageEntry],
        onRetry: @escaping (String) -> Void,
        onCancel: @escaping (String) -> Void
    ) {
        self.entries = entries
        self.onRetry = onRetry
        self.onCancel = onCancel
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(entries) { entry in
                HStack(spacing: 8) {
                    Image(systemName: "clock.arrow.circlepath")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.warning.color)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(entry.text.isEmpty ? "Queued attachment" : entry.text)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Text(entry.createdLabel)
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Spacer()
                    GoatSecondaryButton("Retry") {
                        onRetry(entry.id)
                    }
                    Button {
                        onCancel(entry.id)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Cancel queued message")
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .goatCardStyle(palette)
            }
        }
    }
}

/// Full composer bar with attachment chips, model/effort/mode picker trigger, `@`/`/` autocomplete,
/// send/stop controls, and offline outbox queueing.
public struct ThreadComposerBarView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadDetailViewModel
    public let onMessageSent: () -> Void
    @State private var isFileImporterPresented: Bool = false

    public init(
        viewModel: ThreadDetailViewModel,
        onMessageSent: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        self.onMessageSent = onMessageSent
    }

    private var isThreadLoaded: Bool {
        if case .loaded = viewModel.loadState { return true }
        return false
    }

    private var railPhrase: ComposerRailPhrase {
        let config = viewModel.composerConfig
        let model = viewModel.availableModels.first { $0.id == config.modelID }
        return ComposerRailPhrase(
            config: config,
            supportsEffort: model?.supportsReasoningEffort ?? true,
            providerLabel: model?.providerLabel
        )
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !viewModel.autocompleteSuggestions.isEmpty {
                ComposerAutocompletePanel(items: viewModel.autocompleteSuggestions) { item in
                    viewModel.applyAutocompleteItem(item)
                }
            }

            if !viewModel.outboxEntries.isEmpty {
                ThreadOutboxStripView(
                    entries: viewModel.outboxEntries,
                    onRetry: { id in Task { await viewModel.retryOutboxEntry(id: id) } },
                    onCancel: { id in Task { await viewModel.cancelOutboxEntry(id: id) } }
                )
            }

            if let error = viewModel.sendErrorMessage {
                Text(error)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 4)
            }

            if !viewModel.stagedAttachments.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(viewModel.stagedAttachments) { item in
                            HStack(spacing: 6) {
                                Image(systemName: "paperclip")
                                    .font(.system(size: 12))
                                    .foregroundStyle(palette.iconMuted.color)
                                Text(item.fileName)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Button {
                                    viewModel.removeStagedAttachment(id: item.id)
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.system(size: 14))
                                        .foregroundStyle(palette.iconMuted.color)
                                        .goatMinTouchTarget()
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Remove \(item.fileName)")
                            }
                            .padding(.leading, 12)
                            .padding(.trailing, 2)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color)
                            .clipShape(Capsule())
                            .overlay(
                                Capsule().strokeBorder(palette.border.color, lineWidth: 1)
                            )
                        }
                    }
                }
            }

            HStack(spacing: 8) {
                Button {
                    viewModel.isModelPickerPresented = true
                } label: {
                    ComposerRailPhraseView(phrase: railPhrase)
                }
                .buttonStyle(.plain)
                // The picker edits the loaded thread's settings; before load there is nothing to edit.
                .disabled(!isThreadLoaded)
                .opacity(isThreadLoaded ? 1 : 0.5)
                .accessibilityLabel(railPhrase.accessibilityLabel)
                .accessibilityHint("Opens model, effort and mode settings")

                Spacer()

                if viewModel.isMachineOffline {
                    Text("Offline · Outbox")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.warning.color)
                }
            }

            HStack(alignment: .bottom, spacing: 8) {
                Button {
                    isFileImporterPresented = true
                } label: {
                    Image(systemName: "paperclip")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Attach file")

                TextField("Reply, @mention, or /command", text: $viewModel.draftText, axis: .vertical)
                    .lineLimit(1...6)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.vertical, 10)

                if viewModel.isStreamingActive && !viewModel.canSendDraft {
                    Button {
                        Task { await viewModel.stopActiveRun() }
                    } label: {
                        Image(systemName: "stop.fill")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.primaryForeground.color)
                            .frame(width: 34, height: 34)
                            .background(palette.danger.color)
                            .clipShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .disabled(viewModel.isStoppingRun)
                    .goatMinTouchTarget()
                    .padding(.trailing, 4)
                    .accessibilityLabel("Stop run")
                } else {
                    Button {
                        Task {
                            await viewModel.sendDraft()
                            onMessageSent()
                        }
                    } label: {
                        Image(systemName: viewModel.isMachineOffline ? "tray.and.arrow.down" : "arrow.up")
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(palette.primaryForeground.color)
                            .frame(width: 34, height: 34)
                            .background(palette.primary.color.opacity(viewModel.canSendDraft ? 1.0 : 0.45))
                            .clipShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .disabled(!viewModel.canSendDraft)
                    .goatMinTouchTarget()
                    .padding(.trailing, 4)
                    .accessibilityLabel(viewModel.isMachineOffline ? "Queue message to outbox" : "Send message")
                }
            }
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: viewModel.composerCornerRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: viewModel.composerCornerRadius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
        .fileImporter(
            isPresented: $isFileImporterPresented,
            allowedContentTypes: [.item],
            allowsMultipleSelection: true
        ) { result in
            switch result {
            case .success(let urls):
                viewModel.stageImportedFileURLs(urls)
            case .failure(let error):
                viewModel.sendErrorMessage = error.localizedDescription
            }
        }
    }
}

/// The closed composer rail's fused model phrase: `[⚡] [provider] Model Effort-or-∞ [Mode]`.
/// Default values stay silent: no bolt at Standard speed, no mode at Auto (`PHIL-02`, `PHIL-06`).
struct ComposerRailPhraseView: View {
    @Environment(\.goatPalette) private var palette
    let phrase: ComposerRailPhrase

    var body: some View {
        HStack(spacing: 5) {
            if phrase.boltCount > 0 {
                ComposerSpeedGlyph(level: phrase.boltCount >= 2 ? .ultrafast : .fast, size: 11)
            }
            if phrase.providerLabel != nil {
                ComposerProviderMark(providerLabel: phrase.providerLabel, size: 14)
            }
            Text(phrase.modelLabel)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
            if let effort = phrase.effortLabel {
                Text(effort)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            if let mode = phrase.modeLabel {
                Text(mode)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Image(systemName: "chevron.down")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
        }
        .padding(.horizontal, 10)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}

/// Model, reasoning effort, and execution mode picker: one sheet in two stages (owner Option A, RN `#6356`).
///
/// Stage 1 is the compact effort sheet; its model line expands the same sheet upward into Stage 2, the model picker,
/// with the effort deck and dropdowns pinned in the thumb zone. Changes apply when the sheet closes, however it closes.
public struct ComposerModelPickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    public let models: [ComposerModelOption]
    public let onSave: (ComposerConfiguration) -> Void
    public let onExtrasChange: ((ComposerPickerExtras) -> Void)?
    private let currentConfig: ComposerConfiguration
    private let traits: [String: ComposerModelTraits]
    private let extras: ComposerPickerExtras
    @State private var session: ComposerPickerSession
    @AppStorage("goat.composer.favoriteModelIDs") private var storedFavorites: String = ""

    /// - Parameters:
    ///   - traits: what each model offers (effort steps, speed, Persistent). Models without an entry fall back to
    ///     `ComposerModelTraits.inferred(from:)`, so speed and `∞` stay hidden until the host reports them.
    ///   - extras: the current speed and Persistent choice.
    ///   - onExtrasChange: receives speed and Persistent changes when the sheet closes.
    public init(
        models: [ComposerModelOption],
        currentConfig: ComposerConfiguration,
        traits: [String: ComposerModelTraits] = [:],
        extras: ComposerPickerExtras = ComposerPickerExtras(),
        initialStage: ComposerPickerStage = .effort,
        onSave: @escaping (ComposerConfiguration) -> Void,
        onExtrasChange: ((ComposerPickerExtras) -> Void)? = nil
    ) {
        self.models = models
        self.onSave = onSave
        self.onExtrasChange = onExtrasChange
        self.currentConfig = currentConfig
        self.traits = traits
        self.extras = extras
        self._session = State(
            initialValue: ComposerPickerSession(
                models: models,
                config: currentConfig,
                traits: traits,
                extras: extras,
                stage: initialStage
            )
        )
    }

    private var stateBinding: Binding<ComposerPickerState> {
        Binding(get: { session.state }, set: { session.update($0) })
    }

    private var detentSelection: Binding<PresentationDetent> {
        Binding(
            get: { session.state.stage == .models ? .large : .height(ComposerPickerLayout.effortStageHeight) },
            set: { next in
                var state = session.state
                if next == .large {
                    if state.stage != .models { state.expand() }
                } else {
                    state.collapse()
                }
                session.update(state)
            }
        )
    }

    public var body: some View {
        ComposerPickerStagesView(state: stateBinding) { dismiss() }
            .presentationDetents([.height(ComposerPickerLayout.effortStageHeight), .large], selection: detentSelection)
            .presentationDragIndicator(.visible)
            .presentationCornerRadius(ComposerPickerLayout.sheetCornerRadius)
            .presentationBackground(palette.sheet.color)
            .onAppear(perform: restoreFavorites)
            .onChange(of: currentConfig) { _, _ in reconcile() }
            .onChange(of: models) { _, _ in reconcile() }
            .onChange(of: traits) { _, _ in reconcile() }
            .onChange(of: extras) { _, _ in reconcile() }
            .onChange(of: session.state.extras.favoriteModelIDs) { _, next in
                storedFavorites = next.sorted().joined(separator: "\n")
            }
            .onDisappear(perform: commit)
    }

    private func reconcile() {
        session.reconcile(models: models, config: currentConfig, traits: traits, extras: extras)
    }

    private func restoreFavorites() {
        var state = session.state
        let stored = Set(storedFavorites.split(separator: "\n").map(String.init))
        for id in stored where !state.extras.favoriteModelIDs.contains(id) {
            state.toggleFavorite(modelID: id)
        }
        session.update(state)
    }

    private func commit() {
        let changes = session.commit()
        if let config = changes.config {
            onSave(config)
        }
        if let extras = changes.extras {
            onExtrasChange?(extras)
        }
    }
}
