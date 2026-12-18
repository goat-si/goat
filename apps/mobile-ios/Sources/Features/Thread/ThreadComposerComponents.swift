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

/// Layout mode of the RN-exact floating composer capsule (`MOBILE_COMPOSER`):
/// starts as a single compact 1-row pill (`48pt`) and expands smoothly to a 2-row capsule
/// with full-width editor above a quiet bottom control rail when multiline, wrapped, or attachments exist.
public enum ComposerCapsuleLayoutMode: Sendable, Equatable {
    case compactOneRow
    case expandedTwoRow

    public static func resolve(
        isMultilineDraft: Bool,
        hasStagedAttachments: Bool,
        hasWrappedCompactLine: Bool = false
    ) -> ComposerCapsuleLayoutMode {
        (isMultilineDraft || hasStagedAttachments || hasWrappedCompactLine) ? .expandedTwoRow : .compactOneRow
    }

    /// Hysteresis helper for measured compact-line wrapping (prevents expand->widen->collapse loops
    /// when wide CJK/Dynamic-Type lines fit on 1 line after widening into the 2-row editor).
    public static func updatedWrapLatch(
        currentLatch: Int?,
        draftLength: Int,
        measuredEditorHeight: CGFloat,
        wasExpanded: Bool,
        threshold: CGFloat = ComposerCapsuleStyle.multilineWrapHeightThreshold
    ) -> Int? {
        guard draftLength > 0 else { return nil }
        if !wasExpanded && measuredEditorHeight > threshold {
            return min(currentLatch ?? draftLength, draftLength)
        }
        if let latch = currentLatch, draftLength < latch {
            return nil
        }
        return currentLatch
    }
}

/// Pure visual specification for the RN-exact floating composer capsule (`MOBILE_COMPOSER`),
/// keeping every surface hex, border opacity, radius, and opaque disabled contrast ratio testable.
public struct ComposerCapsuleStyle: Sendable, Equatable {
    public static let compactRowHeight: CGFloat = GoatTokens.Layout.minTouchTarget
    public static let verticalPadding: CGFloat = 2
    public static let actionCircleSize: CGFloat = 32
    public static let stopSquareSize: CGFloat = 11
    public static let stopSquareCornerRadius: CGFloat = 2.5
    public static let horizontalScreenInset: CGFloat = 12
    public static let expandedEditorHorizontalPadding: CGFloat = 14
    /// Single-line 16pt plain `TextField` with 8pt vertical padding measures ~36–39pt;
    /// crossing 48pt signals a real wrapped second line inside the compact slot.
    public static let multilineWrapHeightThreshold: CGFloat = 48

    public let isDark: Bool
    public let cornerRadius: CGFloat
    public let surface: GoatHexColor
    public let border: GoatHexColor
    public let borderOpacity: Double
    public let shadowOpacity: Double
    public let shadowRadius: CGFloat
    public let shadowYOffset: CGFloat
    public let sendEnabledBackground: GoatHexColor
    public let sendEnabledForeground: GoatHexColor
    public let sendDisabledBackground: GoatHexColor
    public let sendDisabledForeground: GoatHexColor
    public let stopBackground: GoatHexColor
    public let stopForeground: GoatHexColor
    public let stopPendingBackground: GoatHexColor

    public static func resolved(for palette: GoatColorPalette) -> ComposerCapsuleStyle {
        let isDark = palette.screen.relativeLuminance < 0.18
        let surface = isDark ? palette.groupedCard : palette.card
        return ComposerCapsuleStyle(
            isDark: isDark,
            cornerRadius: GoatTokens.Radius.composerCompact,
            surface: surface,
            border: palette.border,
            borderOpacity: isDark ? 0.68 : 0.85,
            shadowOpacity: isDark ? 0.30 : 0.08,
            shadowRadius: isDark ? 16 : 12,
            shadowYOffset: 4,
            sendEnabledBackground: palette.primary,
            sendEnabledForeground: palette.primaryForeground,
            sendDisabledBackground: palette.iconMuted,
            sendDisabledForeground: palette.primaryForeground,
            stopBackground: palette.primary,
            stopForeground: palette.primaryForeground,
            stopPendingBackground: palette.iconMuted
        )
    }
}

/// Custom button style preserving 100% opaque disabled styling (preventing SwiftUI `.plain`
/// disabled opacity attenuation from eroding the >= 3.0:1 opaque disabled Send CTA contrast).
private struct OpaqueComposerActionButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .opacity(configuration.isPressed ? 0.72 : 1.0)
    }
}

/// Single-identity SwiftUI `Layout` repositioning the 4 composer subviews (`[attach, editor, model, action]`)
/// between 1-row compact and 2-row expanded geometry without remounting `TextField` or losing IME/focus state.
struct ComposerCapsuleLayout: Layout {
    let isExpanded: Bool
    let hasStagedAttachments: Bool

    func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        guard subviews.count == 4 else { return .zero }
        let width = proposal.width ?? 366
        let attach = subviews[0]
        let editor = subviews[1]
        let model = subviews[2]
        let action = subviews[3]
        let rowHeight = ComposerCapsuleStyle.compactRowHeight

        if !isExpanded {
            let attachSize = attach.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))
            let actionSize = action.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))
            let maxModelWidth = max(0, width - attachSize.width - actionSize.width - 80)
            let modelSize = model.sizeThatFits(ProposedViewSize(width: maxModelWidth, height: rowHeight))
            let editorWidth = max(
                0,
                width - attachSize.width - actionSize.width - modelSize.width - 10
            )
            let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))
            return CGSize(width: width, height: max(rowHeight, editorSize.height))
        }

        let topPad: CGFloat = hasStagedAttachments ? 6 : 10
        let editorGap: CGFloat = 4
        let editorWidth = max(0, width - ComposerCapsuleStyle.expandedEditorHorizontalPadding * 2)
        let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))
        let totalHeight = topPad + max(36, editorSize.height) + editorGap + rowHeight
        return CGSize(width: width, height: totalHeight)
    }

    func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        guard subviews.count == 4 else { return }
        let attach = subviews[0]
        let editor = subviews[1]
        let model = subviews[2]
        let action = subviews[3]
        let rowHeight = ComposerCapsuleStyle.compactRowHeight

        let attachSize = attach.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))
        let actionSize = action.sizeThatFits(ProposedViewSize(width: rowHeight, height: rowHeight))

        if !isExpanded {
            let railMidY = bounds.maxY - rowHeight / 2
            let actionX = bounds.maxX - actionSize.width - 2
            let maxModelWidth = max(0, actionX - bounds.minX - attachSize.width - 60)
            let modelSize = model.sizeThatFits(ProposedViewSize(width: maxModelWidth, height: rowHeight))
            let modelX = actionX - modelSize.width - 2
            let editorX = bounds.minX + attachSize.width + 2
            let editorWidth = max(0, modelX - editorX - 4)
            let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))

            attach.place(
                at: CGPoint(x: bounds.minX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(attachSize)
            )
            editor.place(
                at: CGPoint(x: editorX, y: bounds.midY),
                anchor: .leading,
                proposal: ProposedViewSize(width: editorWidth, height: editorSize.height)
            )
            model.place(
                at: CGPoint(x: modelX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(width: modelSize.width, height: min(rowHeight, modelSize.height))
            )
            action.place(
                at: CGPoint(x: actionX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(actionSize)
            )
        } else {
            let topPad: CGFloat = hasStagedAttachments ? 6 : 10
            let editorX = bounds.minX + ComposerCapsuleStyle.expandedEditorHorizontalPadding
            let editorWidth = max(0, bounds.width - ComposerCapsuleStyle.expandedEditorHorizontalPadding * 2)
            let editorSize = editor.sizeThatFits(ProposedViewSize(width: editorWidth, height: nil))
            let editorHeight = max(36, editorSize.height)

            editor.place(
                at: CGPoint(x: editorX, y: bounds.minY + topPad),
                anchor: .topLeading,
                proposal: ProposedViewSize(width: editorWidth, height: editorHeight)
            )

            let railMidY = bounds.maxY - rowHeight / 2
            let actionX = bounds.maxX - actionSize.width - 2
            let modelX = bounds.minX + attachSize.width
            let maxModelWidth = max(0, actionX - modelX - 8)
            let modelSize = model.sizeThatFits(ProposedViewSize(width: maxModelWidth, height: rowHeight))

            attach.place(
                at: CGPoint(x: bounds.minX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(attachSize)
            )
            model.place(
                at: CGPoint(x: modelX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(width: min(maxModelWidth, modelSize.width), height: min(rowHeight, modelSize.height))
            )
            action.place(
                at: CGPoint(x: actionX, y: railMidY),
                anchor: .leading,
                proposal: ProposedViewSize(actionSize)
            )
        }
    }
}

/// Full composer bar with RN-exact floating `27pt` capsule, single-identity 1-row compact -> 2-row expanded layout,
/// monochrome `+` attachment trigger, quiet bottom rail phrase, solid monochrome Send/Stop CTA,
/// `@`/`/` autocomplete, and offline outbox queueing.
public struct ThreadComposerBarView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ThreadDetailViewModel
    public let onMessageSent: () -> Void
    private let extras: ComposerPickerExtras
    @State private var isFileImporterPresented: Bool = false
    @State private var measuredEditorHeight: CGFloat = 0
    @State private var wrappedCompactLatchLength: Int?

    public init(
        viewModel: ThreadDetailViewModel,
        onMessageSent: @escaping () -> Void
    ) {
        self.init(viewModel: viewModel, extras: ComposerPickerExtras(), onMessageSent: onMessageSent)
    }

    public init(
        viewModel: ThreadDetailViewModel,
        extras: ComposerPickerExtras,
        onMessageSent: @escaping () -> Void
    ) {
        self.viewModel = viewModel
        self.extras = extras
        self.onMessageSent = onMessageSent
    }

    private var isThreadLoaded: Bool {
        if case .loaded = viewModel.loadState { return true }
        return false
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

    private var railPhrase: ComposerRailPhrase {
        let config = viewModel.composerConfig
        let model = viewModel.availableModels.first { $0.id == config.modelID }
        return ComposerRailPhrase(
            config: config,
            extras: extras,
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
                    .padding(.horizontal, 6)
            }

            if viewModel.isMachineOffline {
                HStack(spacing: 5) {
                    Image(systemName: "wifi.slash")
                        .font(.system(size: 11, weight: .semibold))
                    Text("Offline · Outbox")
                        .font(GoatTokens.Typography.badge)
                }
                .foregroundStyle(palette.warning.color)
                .padding(.horizontal, 6)
            }

            composerCapsule
                .animation(.snappy(duration: 0.18), value: layoutMode)
        }
        .padding(.horizontal, ComposerCapsuleStyle.horizontalScreenInset)
        .padding(.top, 8)
        .padding(.bottom, 10)
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
        .onChange(of: viewModel.draftText) { _, newDraft in
            updateWrapLatch(draftLength: newDraft.count, editorHeight: measuredEditorHeight)
        }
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
        let shape = RoundedRectangle(cornerRadius: style.cornerRadius, style: .continuous)
        let isExpanded = layoutMode == .expandedTwoRow

        return VStack(alignment: .leading, spacing: 0) {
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
                trailingActionButton
            }
        }
        .padding(.vertical, ComposerCapsuleStyle.verticalPadding)
        .background(style.surface.color)
        .clipShape(shape)
        .overlay(
            shape.strokeBorder(
                style.border.color.opacity(style.borderOpacity),
                lineWidth: GoatTokens.Layout.borderWidth
            )
        )
        .shadow(
            color: Color.black.opacity(style.shadowOpacity),
            radius: style.shadowRadius,
            x: 0,
            y: style.shadowYOffset
        )
    }

    private var plainComposerField: some View {
        TextField(
            "",
            text: $viewModel.draftText,
            prompt: Text("Message").foregroundStyle(palette.iconMuted.color),
            axis: .vertical
        )
        .textFieldStyle(.plain)
        .lineLimit(1...6)
        .font(.system(size: 16, weight: .regular))
        .foregroundStyle(palette.foreground.color)
        .tint(palette.focus.color)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.height
        } action: { _, newHeight in
            measuredEditorHeight = newHeight
            updateWrapLatch(draftLength: viewModel.draftText.count, editorHeight: newHeight)
        }
        .accessibilityLabel("Message")
    }

    private var attachmentButton: some View {
        Button {
            isFileImporterPresented = true
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 20, weight: .regular))
                .foregroundStyle(palette.icon.color)
                .frame(
                    width: GoatTokens.Layout.minTouchTarget,
                    height: GoatTokens.Layout.minTouchTarget
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Add attachment")
    }

    private func modelPickerTrigger(iconOnly: Bool) -> some View {
        Button {
            viewModel.isModelPickerPresented = true
        } label: {
            ComposerRailPhraseView(phrase: railPhrase, iconOnly: iconOnly)
        }
        .buttonStyle(.plain)
        // The picker edits the loaded thread's settings; before load there is nothing to edit.
        .disabled(!isThreadLoaded)
        .opacity(isThreadLoaded ? 1 : 0.5)
        .accessibilityLabel(railPhrase.accessibilityLabel)
        .accessibilityHint("Opens model, effort and mode settings")
    }

    @ViewBuilder
    private var trailingActionButton: some View {
        let style = capsuleStyle
        if viewModel.isStreamingActive && !viewModel.canSendDraft {
            Button {
                Task { await viewModel.stopActiveRun() }
            } label: {
                ZStack {
                    Circle()
                        .fill(
                            (viewModel.isStoppingRun ? style.stopPendingBackground : style.stopBackground).color
                        )
                        .frame(
                            width: ComposerCapsuleStyle.actionCircleSize,
                            height: ComposerCapsuleStyle.actionCircleSize
                        )
                    RoundedRectangle(
                        cornerRadius: ComposerCapsuleStyle.stopSquareCornerRadius,
                        style: .continuous
                    )
                    .fill(style.stopForeground.color)
                    .frame(
                        width: ComposerCapsuleStyle.stopSquareSize,
                        height: ComposerCapsuleStyle.stopSquareSize
                    )
                }
                .frame(
                    width: GoatTokens.Layout.minTouchTarget,
                    height: GoatTokens.Layout.minTouchTarget
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(OpaqueComposerActionButtonStyle())
            .disabled(viewModel.isStoppingRun)
            .accessibilityLabel("Stop run")
        } else {
            let enabled = viewModel.canSendDraft
            Button {
                Task {
                    await viewModel.sendDraft()
                    onMessageSent()
                }
            } label: {
                ZStack {
                    Circle()
                        .fill(
                            (enabled ? style.sendEnabledBackground : style.sendDisabledBackground).color
                        )
                        .frame(
                            width: ComposerCapsuleStyle.actionCircleSize,
                            height: ComposerCapsuleStyle.actionCircleSize
                        )
                    Image(systemName: viewModel.isMachineOffline ? "tray.and.arrow.down" : "arrow.up")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(
                            (enabled ? style.sendEnabledForeground : style.sendDisabledForeground).color
                        )
                }
                .frame(
                    width: GoatTokens.Layout.minTouchTarget,
                    height: GoatTokens.Layout.minTouchTarget
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(OpaqueComposerActionButtonStyle())
            .disabled(!enabled)
            .accessibilityLabel(viewModel.isMachineOffline ? "Queue message to outbox" : "Send message")
        }
    }

    private var stagedAttachmentsStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(viewModel.stagedAttachments) { item in
                    HStack(spacing: 6) {
                        Image(systemName: "doc")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                        Text(item.fileName)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Button {
                            viewModel.removeStagedAttachment(id: item.id)
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .goatMinTouchTarget()
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Remove \(item.fileName)")
                    }
                    .padding(.leading, 10)
                    .padding(.trailing, 2)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.recessedTray.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
            }
            .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            .padding(.top, 10)
            .padding(.bottom, 2)
        }
    }
}

/// Icon-only permission / execution mode cue for the closed composer rail (`PHIL-02`).
enum ComposerModeCue {
    static func symbolName(for modeLabel: String?) -> String {
        switch modeLabel {
        case AgentExecutionMode.plan.rawValue:
            return "list.bullet.clipboard"
        case AgentExecutionMode.ask.rawValue:
            return "lock.shield"
        default:
            return "checkmark.shield"
        }
    }

    static func isDefaultMode(_ modeLabel: String?) -> Bool {
        modeLabel == nil
    }
}

/// The closed composer rail's fused model phrase: `[⚡] [provider] Model Effort-or-∞ [mode icon] [▾]`.
/// Default values stay silent: no bolt at Standard speed, icon-only permission cue (`PHIL-02`, `PHIL-06`).
struct ComposerRailPhraseView: View {
    @Environment(\.goatPalette) private var palette
    let phrase: ComposerRailPhrase
    var iconOnly: Bool = false

    private var showsModeIcon: Bool {
        !iconOnly || !ComposerModeCue.isDefaultMode(phrase.modeLabel)
    }

    private var isNonDefaultMode: Bool {
        !ComposerModeCue.isDefaultMode(phrase.modeLabel)
    }

    var body: some View {
        HStack(spacing: iconOnly ? 4 : 5) {
            if phrase.boltCount > 0 {
                ComposerSpeedGlyph(level: phrase.boltCount >= 2 ? .ultrafast : .fast, size: 11)
            }
            if phrase.providerLabel != nil || iconOnly {
                GoatProviderGlyph(
                    provider: phrase.providerLabel,
                    size: iconOnly ? 16 : 14,
                    renderingMode: .monochrome,
                    decorative: true
                )
                .foregroundStyle(palette.icon.color)
            }
            if !iconOnly {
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
            } else if phrase.isPersistent {
                Image(systemName: "infinity")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            if showsModeIcon {
                Image(systemName: ComposerModeCue.symbolName(for: phrase.modeLabel))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(isNonDefaultMode ? palette.icon.color : palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            Image(systemName: "chevron.down")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
        }
        .padding(.horizontal, iconOnly ? 6 : 8)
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
