import SwiftUI

/// The Library Artifacts list (RN `ArtifactsBrowser.tsx:815-939`): loading, waiting, error, then the source
/// badge, kind chips, empty card and the Pinned and Recent groups. Rows push the Artifact screen; the
/// ellipsis pushes it with the More sheet open (`LibraryTabScreen.tsx:521-531`).
public struct ArtifactsBrowserView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: ArtifactsBrowserModel
    let connected: Bool
    let connecting: Bool
    let searchQuery: String
    let refreshKey: Int
    /// nil while the Artifact screen is unregistered: rows show without tap targets.
    let onOpenArtifact: ((ArtifactRecord) -> Void)?
    let onOpenActions: ((ArtifactRecord) -> Void)?

    public init(
        model: ArtifactsBrowserModel,
        connected: Bool,
        connecting: Bool,
        searchQuery: String,
        refreshKey: Int,
        onOpenArtifact: ((ArtifactRecord) -> Void)?,
        onOpenActions: ((ArtifactRecord) -> Void)?
    ) {
        self.model = model
        self.connected = connected
        self.connecting = connecting
        self.searchQuery = searchQuery
        self.refreshKey = refreshKey
        self.onOpenArtifact = onOpenArtifact
        self.onOpenActions = onOpenActions
    }

    private struct LoadKey: Equatable {
        let connected: Bool
        let refreshKey: Int
    }

    private struct LiveKey: Equatable {
        let connected: Bool
        let machineID: String
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        content
            .task(id: LoadKey(connected: connected, refreshKey: refreshKey)) {
                await model.loadList(connected: connected)
            }
            .task(id: LiveKey(connected: connected, machineID: model.machineID)) {
                await model.observeLiveChanges(connected: connected)
            }
    }

    @ViewBuilder
    private var content: some View {
        switch model.listState {
        case .loading:
            LibraryLoadingCard(label: "Loading artifacts...")
                .accessibilityIdentifier("artifacts-loading")
        case .error where !connected && connecting:
            LibraryLoadingCard(label: "Waiting for connection…")
                .accessibilityIdentifier("artifacts-waiting")
        case .error(let message):
            let copy = model.errorCopy(message: message, connected: connected)
            LibraryMessageCard(title: copy.title, message: copy.body) {
                if connected, model.canLoad {
                    LibraryCapsuleButton(
                        GoatL10n.string(.actionRetry, locale: effectiveLocale),
                        accessibilityLabel: "Retry loading artifacts",
                        isPrimary: true
                    ) {
                        Task { await model.loadList(connected: connected) }
                    }
                }
            }
            .accessibilityIdentifier("artifacts-error")
        case .ready(_, let source):
            browser(source: source)
        }
    }

    private func browser(source: ArtifactSource) -> some View {
        let groups = model.groups(query: searchQuery)
        return VStack(alignment: .leading, spacing: 12) {
            ArtifactSourceBadge(source: source)
            LibraryFlowLayout(spacing: 8) {
                ForEach(ArtifactsModel.kindFilters, id: \.value) { filter in
                    let isSelected = model.kind == filter.value
                    let filterTitle = filter.value == "all"
                        ? GoatL10n.string(.commonAll, locale: effectiveLocale)
                        : filter.label
                    Button {
                        model.kind = filter.value
                    } label: {
                        // RN `ArtifactsBrowser.tsx:890-896` (Screenshot 8): rounded-full capsule pills (px-3 py-2, 14pt).
                        Text(filterTitle)
                            .font(.system(size: 14, weight: .regular))
                            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .background(isSelected ? palette.primary.color : palette.card.color, in: Capsule())
                            .overlay(
                                Capsule().strokeBorder(
                                    isSelected ? Color.clear : palette.border.color,
                                    lineWidth: GoatTokens.Layout.borderWidth
                                )
                            )
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("artifact-filter-\(filter.value)")
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
            }
            if let groups, groups.isEmpty {
                LibraryMessageCard(
                    title: model.emptyTitle(query: searchQuery),
                    message: "Pages, diagrams and reports your agents save on \(model.machineLabel) show up here.",
                    spacing: 8
                )
                .accessibilityIdentifier("artifacts-empty")
            }
            if let groups, !groups.pinned.isEmpty {
                group(title: GoatL10n.string(.threadsPinned, locale: effectiveLocale), records: groups.pinned, source: source)
            }
            if let groups, !groups.recent.isEmpty {
                group(title: "Recent", records: groups.recent, source: source)
            }
        }
    }

    private func group(title: String, records: [ArtifactRecord], source: ArtifactSource) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityAddTraits(.isHeader)
            ForEach(records) { record in
                ArtifactRowView(
                    record: record,
                    source: source,
                    onOpen: onOpenArtifact.map { open in { open(record) } },
                    onActions: onOpenActions.map { open in { open(record) } }
                )
            }
        }
    }
}

/// RN `ArtifactRow` (`ArtifactsBrowser.tsx:175-205`): kind tile, title, "v{n} · {kind} · {source}", star,
/// chevron, and a separate "More options" ellipsis.
struct ArtifactRowView: View {
    @Environment(\.goatPalette) private var palette
    let record: ArtifactRecord
    let source: ArtifactSource
    /// nil while the Artifact screen is unregistered: no tap target, chevron or ellipsis.
    let onOpen: (() -> Void)?
    let onActions: (() -> Void)?

    var body: some View {
        HStack(spacing: 0) {
            if let onOpen {
                Button(action: onOpen) { rowContent(disclosure: true) }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Open \(record.title)")
            } else {
                rowContent(disclosure: false)
                    .accessibilityElement(children: .combine)
            }
            if let onActions {
                Button(action: onActions) {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 17))
                        .foregroundStyle(palette.iconMuted.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 48)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("More options")
            }
        }
        .librarySurface(palette, radius: 16)
    }

    private func rowContent(disclosure: Bool) -> some View {
        HStack(spacing: 12) {
            Image(systemName: ArtifactsModel.symbol(for: record.kind))
                .font(.system(size: 17))
                .foregroundStyle(palette.icon.color)
                .frame(width: 40, height: 40)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(record.title)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(ArtifactsBrowserModel.rowSubtitle(record, source: source))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            if record.starred {
                Image(systemName: "star.fill")
                    .font(.system(size: 14))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            if disclosure {
                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(minHeight: 48)
        .contentShape(Rectangle())
    }
}

/// RN `SourceBadge` (`ArtifactsBrowser.tsx:120-144`).
struct ArtifactSourceBadge: View {
    @Environment(\.goatPalette) private var palette
    let source: ArtifactSource

    var body: some View {
        let label = ArtifactsBrowserModel.sourceBadgeLabel(source)
        HStack(spacing: 4) {
            Image(systemName: ArtifactsBrowserModel.sourceBadgeSymbol(source))
                .font(.system(size: 11))
                .foregroundStyle(palette.iconMuted.color)
            Text(label)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 2)
        .background(palette.groupedCard.color)
        .clipShape(Capsule())
        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}

/// Wrapping row for chips (RN `flex-row flex-wrap gap-2`).
struct LibraryFlowLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = arrange(width: proposal.width ?? .infinity, subviews: subviews)
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(rows.count - 1, 0))
        let width = rows.map(\.width).max() ?? 0
        return CGSize(width: proposal.width ?? width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in arrange(width: bounds.width, subviews: subviews) {
            var x = bounds.minX
            for index in row.indices {
                let size = subviews[index].sizeThatFits(.unspecified)
                let yOffset = y + (row.height - size.height) / 2
                subviews[index].place(at: CGPoint(x: x, y: yOffset), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row {
        var indices: [Int] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func arrange(width: CGFloat, subviews: Subviews) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(.unspecified)
            let needed = current.indices.isEmpty ? size.width : current.width + spacing + size.width
            if needed > width, !current.indices.isEmpty {
                rows.append(current)
                current = Row()
            }
            current.width = current.indices.isEmpty ? size.width : current.width + spacing + size.width
            current.height = max(current.height, size.height)
            current.indices.append(index)
        }
        if !current.indices.isEmpty { rows.append(current) }
        return rows
    }
}
