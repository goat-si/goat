import SwiftUI

/// The pushed Artifact screen (RN `ArtifactViewerScreen.tsx:62-146` gate and nav title, body from
/// `ArtifactsBrowser.tsx:559-754`): meta line, version strip, pin row, content card and the bottom bar
/// Preview | Source, Versions, Share, More. The sheets live in `ArtifactViewerSheets.swift`.
public struct ArtifactViewerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: ArtifactViewerModel
    let connected: Bool
    let connecting: Bool
    /// Called after a delete; the opener pops this screen and shows "Artifact deleted".
    let onDeleted: () -> Void

    public init(
        model: ArtifactViewerModel,
        connected: Bool,
        connecting: Bool,
        onDeleted: @escaping () -> Void
    ) {
        self.model = model
        self.connected = connected
        self.connecting = connecting
        self.onDeleted = onDeleted
    }

    private struct ConnectionKey: Equatable {
        let connected: Bool
        let connecting: Bool
    }

    private struct LiveObservationKey: Equatable {
        let connected: Bool
        let machineID: String
        let artifactID: String
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        VStack(spacing: 0) {
            if model.closedMessage != nil {
                gateScroll { closedCard }
            } else if model.artifact == nil {
                gateScroll { gate }
            } else {
                switch model.previewLayout {
                case .page: pagePreview
                case .card: viewerScroll
                }
                bottomBar
            }
        }
        .background(palette.screen.color)
        .navigationTitle(model.title)
        .modifier(FilesHeaderTitleModifier(title: model.title, subtitle: model.route.machineLabel, mutedColor: palette.foregroundMuted.color))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .sheet(item: $model.sheet) { sheet in
            Group {
                if sheet == .edit {
                    ArtifactEditorSheet(model: model)
                } else {
                    ArtifactViewerSheet(model: model, sheet: sheet, onDeleted: onDeleted)
                }
            }
            .environment(\.goatPalette, palette)
        }
        .task(id: ConnectionKey(connected: connected, connecting: connecting)) {
            await model.start(connected: connected, connecting: connecting)
        }
        .task(id: LiveObservationKey(connected: connected, machineID: model.route.machineID, artifactID: model.route.artifactID)) {
            await model.observeLiveChanges(connected: connected)
        }
    }

    private func gateScroll<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) { content() }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    /// RN gate (`ArtifactViewerScreen.tsx:106-128`).
    @ViewBuilder
    private var gate: some View {
        if model.gateStatus == .waiting {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(GoatL10n.sourceText("Waiting for connection…"))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        } else {
            Text(model.gateStatus == .failed ? GoatL10n.sourceText("Could not load artifacts") : GoatL10n.sourceText("Opening artifact..."))
                .foregroundStyle(palette.foreground.color)
        }
        if model.gateStatus == .failed, model.offersRetry(connected: connected) {
            LibraryCapsuleButton(GoatL10n.string(.actionRetry, locale: effectiveLocale)) {
                Task { await model.start(connected: connected, connecting: connecting) }
            }
        }
    }

    /// The browser's list error after a denial or a missing artifact (`ArtifactsBrowser.tsx:847-872`).
    private var closedCard: some View {
        LibraryMessageCard(
            title: connected ? GoatL10n.sourceText("Could not load artifacts") : GoatL10n.sourceText("Connect to \(model.route.machineLabel) to browse artifacts"),
            message: connected ? GoatL10n.sourceText("Try again in a moment.") : GoatL10n.sourceText("Artifacts you open while connected stay readable here offline.")
        ) {
            if model.offersRetry(connected: connected) {
                LibraryCapsuleButton(
                    GoatL10n.string(.actionRetry, locale: effectiveLocale),
                    accessibilityLabel: GoatL10n.sourceText("Retry loading artifacts"),
                    isPrimary: true
                ) {
                    Task { await model.start(connected: connected, connecting: connecting) }
                }
            }
        }
    }

    /// An HTML artifact from edge to edge. Only a copy read without its machine keeps the version line above it.
    private var pagePreview: some View {
        VStack(spacing: 0) {
            if !connected, case .ready(_, .cached) = model.text {
                metaRow
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            ArtifactContentView(model: model, connected: connected, connecting: connecting)
                .opensLinksInApp(from: InAppWebLinkContext(environmentID: model.route.machineID))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .accessibilityIdentifier("artifact-viewer-page")
    }

    private var viewerScroll: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                metaRow
                if !model.versions.isEmpty { versionStrip }
                pinRow
                contentCard
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityIdentifier("artifact-viewer-scroll")
    }

    private var metaRow: some View {
        LibraryFlowLayout(spacing: 8) {
            Text(ArtifactsModel.kindLabel(model.artifact?.kind ?? ""))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
            Text(model.versionLine)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if case .ready(_, let source) = model.text {
                ArtifactSourceBadge(source: source)
            }
        }
    }

    private var versionStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(model.versions) { version in
                    let active = version.version == model.version
                    Button {
                        Task { await model.selectVersion(version.version) }
                    } label: {
                        HStack(spacing: 4) {
                            if version.pinned {
                                Image(systemName: "pin")
                                    .font(.system(size: 11))
                                    .foregroundStyle(active ? palette.primaryForeground.color : palette.iconMuted.color)
                            }
                            Text("v\(version.version)")
                                .font(.caption)
                                .monospacedDigit()
                                .foregroundStyle(active ? palette.primaryForeground.color : palette.foreground.color)
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 4)
                        .background(active ? palette.primary.color : Color.clear)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Version \(version.version)"))
                    .accessibilityAddTraits(active ? .isSelected : [])
                }
            }
            .padding(4)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .accessibilityIdentifier("artifact-versions")
    }

    @ViewBuilder
    private var pinRow: some View {
        if let current = model.currentVersion, let toggle = model.currentPinToggle {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Text(GoatL10n.sourceText("Version \(current.version) · \(ArtifactL10n.change(current.change)) · \(current.createdAt.formatted(date: .numeric, time: .standard))"))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button {
                        Task { await model.togglePin(version: current.version, pinned: toggle.action == .pin) }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: toggle.action == .pin ? "pin" : "pin.slash")
                                .font(.system(size: 13))
                            Text(toggle.action == .pin
                                ? GoatL10n.string(.threadsPin, locale: effectiveLocale)
                                : GoatL10n.string(.threadsUnpin, locale: effectiveLocale))
                                .font(.footnote.weight(.medium))
                        }
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 36)
                        .background(palette.groupedCard.color)
                        .clipShape(Capsule())
                        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    }
                    .buttonStyle(.plain)
                    .disabled(toggle.disabled || model.pinBusy)
                    .opacity(toggle.disabled || model.pinBusy ? 0.45 : 1)
                    .accessibilityLabel(toggle.action == .pin ? GoatL10n.sourceText("Pin this version") : GoatL10n.sourceText("Unpin this version"))
                }
                if toggle.disabled {
                    Text(toggle.reason == .limit
                        ? GoatL10n.sourceText("\(ArtifactsModel.maxPinnedVersions) versions are pinned, the most an artifact keeps. Unpin one to pin this one.")
                        : GoatL10n.sourceText("Connect to \(model.route.machineLabel) to change pins."))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                if let message = model.pinMessage {
                    Text(message).font(.caption).foregroundStyle(palette.foreground.color)
                }
            }
        }
    }

    @ViewBuilder
    private var contentCard: some View {
        // A chart and a diagram bring a card of their own.
        let isBareChart = (model.mode == .chart || model.mode == .mermaid) && !model.showSource
        ArtifactContentView(model: model, connected: connected, connecting: connecting)
            .opensLinksInApp(from: InAppWebLinkContext(environmentID: model.route.machineID))
            .padding(isBareChart ? EdgeInsets(top: 16, leading: 0, bottom: 16, trailing: 0) : EdgeInsets(top: 16, leading: 16, bottom: 16, trailing: 16))
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(isBareChart ? Color.clear : palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    /// RN bottom bar (`ArtifactsBrowser.tsx:740-754`).
    private var bottomBar: some View {
        let textReady: Bool = { if case .ready = model.text { return true }; return false }()
        let previewLabel = GoatL10n.string(.notesPreview, locale: effectiveLocale)
        let shareLabel = GoatL10n.string(.actionShare, locale: effectiveLocale)
        return HStack {
            Button {
                model.showSource.toggle()
            } label: {
                HStack(spacing: 0) {
                    segment(previewLabel, active: !model.showSource)
                    segment(GoatL10n.sourceText("Source"), active: model.showSource)
                }
                .padding(4)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(model.showSource ? previewLabel : GoatL10n.sourceText("Source"))
            Spacer()
            barButton(GoatL10n.sourceText("Versions"), symbol: "list.bullet") { model.actionError = nil; model.sheet = .versions }
            Spacer()
            barButton(shareLabel, symbol: "square.and.arrow.up") { model.actionError = nil; model.sheet = .share }
                .disabled(!textReady)
                .opacity(textReady ? 1 : 0.45)
            Spacer()
            barButton(GoatL10n.sourceText("More"), symbol: "ellipsis") { model.actionError = nil; model.sheet = .more }
        }
        .padding(12)
        .background(palette.screen.color)
        .overlay(alignment: .top) { Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth) }
    }

    private func segment(_ title: String, active: Bool) -> some View {
        Text(title)
            .font(.caption)
            .foregroundStyle(active ? palette.primaryForeground.color : palette.foregroundMuted.color)
            .padding(.horizontal, 8)
            .padding(.vertical, 8)
            .background(active ? palette.primary.color : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func barButton(_ title: String, symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: symbol).font(.system(size: 16))
                Text(title).font(.caption)
            }
            .foregroundStyle(palette.foregroundMuted.color)
            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
