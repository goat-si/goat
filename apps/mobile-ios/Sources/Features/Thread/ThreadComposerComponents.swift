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
                    HStack(spacing: 5) {
                        Image(systemName: "slider.horizontal.3")
                            .font(.system(size: 12, weight: .medium))
                        Text("\(viewModel.composerConfig.modelLabel) · \(viewModel.composerConfig.effort.rawValue) · \(viewModel.composerConfig.mode.rawValue)")
                            .font(GoatTokens.Typography.badge)
                            .lineLimit(1)
                    }
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Model, reasoning effort, and mode settings")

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

/// Model, reasoning effort, and execution mode picker sheet.
public struct ComposerModelPickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    public let models: [ComposerModelOption]
    @State private var draftConfig: ComposerConfiguration
    public let onSave: (ComposerConfiguration) -> Void

    public init(
        models: [ComposerModelOption],
        currentConfig: ComposerConfiguration,
        onSave: @escaping (ComposerConfiguration) -> Void
    ) {
        self.models = models
        self._draftConfig = State(initialValue: currentConfig)
        self.onSave = onSave
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Model")
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        ForEach(models) { model in
                            let selected = draftConfig.modelID == model.id
                            Button {
                                draftConfig.modelID = model.id
                                draftConfig.modelLabel = model.displayName
                            } label: {
                                HStack {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(model.displayName)
                                            .font(GoatTokens.Typography.rowTitle)
                                            .foregroundStyle(palette.foreground.color)
                                        Text(model.providerLabel)
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                    }
                                    Spacer()
                                    if selected {
                                        Image(systemName: "checkmark")
                                            .font(.system(size: 14, weight: .semibold))
                                            .foregroundStyle(palette.primary.color)
                                    }
                                }
                                .padding(GoatTokens.Layout.cardPadding)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .goatCardStyle(palette)
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Reasoning effort")
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        HStack(spacing: 8) {
                            ForEach(ReasoningEffortLevel.allCases) { level in
                                GoatFilterChip(level.rawValue, isSelected: draftConfig.effort == level) {
                                    draftConfig.effort = level
                                }
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text("Execution mode")
                            .font(GoatTokens.Typography.sectionTitle)
                            .foregroundStyle(palette.foreground.color)
                        ForEach(AgentExecutionMode.allCases) { mode in
                            let selected = draftConfig.mode == mode
                            Button {
                                draftConfig.mode = mode
                            } label: {
                                HStack {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(mode.rawValue)
                                            .font(GoatTokens.Typography.rowTitle)
                                            .foregroundStyle(palette.foreground.color)
                                        Text(mode.subtitle)
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                    }
                                    Spacer()
                                    if selected {
                                        Image(systemName: "checkmark")
                                            .font(.system(size: 14, weight: .semibold))
                                            .foregroundStyle(palette.primary.color)
                                    }
                                }
                                .padding(GoatTokens.Layout.cardPadding)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .goatCardStyle(palette)
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    GoatPrimaryButton("Apply", isFullWidth: true) {
                        onSave(draftConfig)
                        dismiss()
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Composer Settings")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }
}
