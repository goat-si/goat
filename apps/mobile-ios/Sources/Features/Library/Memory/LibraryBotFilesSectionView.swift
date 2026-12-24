import Foundation
import Observation
import SwiftUI

/// Filter segment for Bot Files inside Library > Files (RN `MobileBotLibrary.tsx`).
public enum LibraryBotFileFilter: String, CaseIterable, Identifiable, Sendable {
    case all
    case media
    case files

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .all: return GoatL10n.sourceText("All")
        case .media: return GoatL10n.sourceText("Media")
        case .files: return GoatL10n.sourceText("Files")
        }
    }
}

/// ViewModel backing Bot Files access in Library > Files (`MobileBotLibrary.tsx`).
@Observable
@MainActor
public final class LibraryBotFilesModel {
    public enum LoadState: Sendable, Equatable {
        case idle
        case loading
        case loaded([LibraryBotFileEntry])
        case failed(String)
    }

    public let machineID: String
    public var filter: LibraryBotFileFilter = .all
    public private(set) var loadState: LoadState = .idle
    private let client: any GoatLibraryClientProtocol
    private var requestGeneration: UInt64 = 0

    public init(client: any GoatLibraryClientProtocol, machineID: String) {
        self.client = client
        self.machineID = machineID
    }

    public var allFiles: [LibraryBotFileEntry] {
        if case .loaded(let entries) = loadState { return entries }
        return []
    }

    public func filteredFiles(searchQuery: String) -> [LibraryBotFileEntry] {
        let needle = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return allFiles.filter { entry in
            switch filter {
            case .all: break
            case .media: guard entry.isMedia else { return false }
            case .files: guard !entry.isMedia else { return false }
            }
            guard !needle.isEmpty else { return true }
            return entry.relativePath.lowercased().contains(needle)
                || entry.name.lowercased().contains(needle)
        }
    }

    public func load(connected: Bool) async {
        requestGeneration &+= 1
        let generation = requestGeneration
        guard connected else {
            loadState = .idle
            return
        }
        loadState = .loading
        do {
            let loaded = try await client.loadBotFiles(machineID: machineID)
            guard generation == requestGeneration, !Task.isCancelled else { return }
            loadState = .loaded(loaded)
        } catch is CancellationError {
            return
        } catch {
            guard generation == requestGeneration, !Task.isCancelled else { return }
            loadState = .failed(GoatCoreError.sanitizeErrorText(error.localizedDescription, fallback: GoatL10n.sourceText("Could not load bot files.")))
        }
    }
}

/// Renders Bot Files under Library > Files (RN `LibraryTabScreen.tsx:627-633`, `MobileBotLibrary.tsx`).
struct LibraryBotFilesSectionView: View {
    @Environment(\.goatPalette) private var palette
    @State private var model: LibraryBotFilesModel
    let machine: MachineSummary
    let connected: Bool
    let searchQuery: String
    let onOpenArtifact: ((ArtifactViewerRoute) -> Void)?

    init(
        machine: MachineSummary,
        client: any GoatLibraryClientProtocol,
        connected: Bool,
        searchQuery: String,
        onOpenArtifact: ((ArtifactViewerRoute) -> Void)?
    ) {
        _model = State(initialValue: LibraryBotFilesModel(client: client, machineID: machine.id))
        self.machine = machine
        self.connected = connected
        self.searchQuery = searchQuery
        self.onOpenArtifact = onOpenArtifact
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(GoatL10n.sourceText("Bot files"))
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.foregroundMuted.color)
                .textCase(.uppercase)

            if !connected {
                Text(GoatL10n.sourceText("Bot files are unavailable while \(machine.name) is offline."))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                switch model.loadState {
                case .idle, .loading:
                    LibraryLoadingCard(label: GoatL10n.sourceText("Loading bot files…"))
                case .failed(let message):
                    LibraryMessageCard(title: GoatL10n.sourceText("Could not load bot files"), message: message) {
                        LibraryCapsuleButton(GoatL10n.sourceText("Try again")) {
                            Task { await model.load(connected: connected) }
                        }
                    }
                case .loaded(let all):
                    if all.isEmpty {
                        LibraryMessageCard(
                            title: GoatL10n.sourceText("No bot files yet"),
                            message: GoatL10n.sourceText("Files GOAT Bot saves on \(machine.name) will appear here."),
                            spacing: 4
                        )
                    } else {
                        filterPicker
                        let rows = model.filteredFiles(searchQuery: searchQuery)
                        if rows.isEmpty {
                            Text(GoatL10n.sourceText("No bot files match this filter."))
                                .font(GoatTokens.Typography.body)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.vertical, 6)
                        } else {
                            VStack(spacing: 0) {
                                ForEach(rows) { entry in
                                    let subtitleParts: [String] = [
                                        entry.folder.isEmpty ? nil : entry.folder,
                                        entry.sizeBytes > 0 ? StorageCacheBreakdown.formatBytes(entry.sizeBytes) : nil,
                                    ].compactMap { $0 }
                                    let row = LibraryListRow(
                                        symbol: entry.isMedia ? "photo" : "doc.text",
                                        title: entry.name,
                                        lines: subtitleParts.isEmpty ? [entry.relativePath] : [subtitleParts.joined(separator: " · ")],
                                        showsDisclosure: entry.artifactID != nil && onOpenArtifact != nil
                                    )
                                    if let artifactID = entry.artifactID, let onOpenArtifact {
                                        Button {
                                            let cachedRecord = ArtifactRecordCache.shared.record(
                                                machineID: machine.id,
                                                artifactID: artifactID
                                            )
                                            onOpenArtifact(
                                                ArtifactViewerRoute(
                                                    machineID: machine.id,
                                                    machineLabel: machine.name,
                                                    artifactID: artifactID,
                                                    record: cachedRecord
                                                )
                                            )
                                        } label: {
                                            row
                                        }
                                        .buttonStyle(.plain)
                                        .accessibilityLabel(GoatL10n.sourceText("Open \(entry.name)"))
                                    } else {
                                        row.accessibilityElement(children: .combine)
                                    }
                                    Rectangle()
                                        .fill(palette.border.color)
                                        .frame(height: GoatTokens.Layout.hairlineWidth)
                                }
                            }
                        }
                    }
                }
            }
        }
        .padding(.top, 8)
        .accessibilityIdentifier("library-bot-files-section")
        .task(id: connected) {
            await model.load(connected: connected)
        }
    }

    private var filterPicker: some View {
        HStack(spacing: 6) {
            ForEach(LibraryBotFileFilter.allCases) { option in
                let selected = model.filter == option
                Button {
                    model.filter = option
                } label: {
                    Text(option.label)
                        .font(.caption.weight(selected ? .semibold : .medium))
                        .foregroundStyle(selected ? palette.foreground.color : palette.foregroundMuted.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(selected ? palette.groupedCard.color : palette.card.color)
                        .clipShape(Capsule())
                        .overlay(
                            Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
            }
            Spacer(minLength: 0)
        }
    }
}
