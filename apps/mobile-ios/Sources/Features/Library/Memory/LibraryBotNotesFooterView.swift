import Foundation
import Observation
import SwiftUI

/// Loads real GOAT Bot standing notes (`list_bot_notes`) for the Library > Memory footer
/// (RN `MobileBotMemory.tsx:86-250`), partitioning current vs replaced notes with generation guarding.
@Observable
@MainActor
public final class LibraryBotNotesFooterModel {
    public enum LoadState: Sendable, Equatable {
        case idle
        case loading
        case loaded(BotNotesSnapshot)
        case failed(String)
    }

    public let machineID: String
    public let botID: String
    public private(set) var loadState: LoadState = .idle
    public var showReplacedNotes = false
    private let client: any GoatLibraryClientProtocol
    private var requestGeneration: UInt64 = 0

    public init(
        client: any GoatLibraryClientProtocol,
        machineID: String,
        botID: String = ""
    ) {
        self.client = client
        self.machineID = machineID
        self.botID = botID
    }

    public var currentNotes: [BotNoteEntry] {
        guard case .loaded(let snap) = loadState else { return [] }
        return snap.notes.filter { $0.replacedBy == nil }
    }

    public var replacedNotes: [BotNoteEntry] {
        guard case .loaded(let snap) = loadState else { return [] }
        return snap.notes.filter { $0.replacedBy != nil }
    }

    public var isTruncated: Bool {
        guard case .loaded(let snap) = loadState else { return false }
        return snap.truncated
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
            let snapshot = try await client.loadBotNotes(machineID: machineID, botID: botID)
            guard generation == requestGeneration, !Task.isCancelled else { return }
            loadState = .loaded(snapshot)
        } catch is CancellationError {
            return
        } catch {
            guard generation == requestGeneration, !Task.isCancelled else { return }
            loadState = .failed(GoatCoreError.sanitizeErrorText(error.localizedDescription, fallback: GoatL10n.sourceText("Could not load bot notes.")))
        }
    }
}

/// RN `MobileBotMemory` footer inside Library > Memory (`MobileBotMemory.tsx:114-250`,
/// `MobileBotPanelEmpty.tsx:1-11`): explains how GOAT Bot uses notes, loads real bot notes from the
/// host when backed by a `LibraryBotNotesFooterModel`, and offers direct reachability to Notes.
public struct LibraryBotNotesFooterView: View {
    @Environment(\.goatPalette) private var palette
    public let connected: Bool
    public let botName: String
    public let staticNotes: [String]
    public let onOpenNotes: (() -> Void)?
    @State private var model: LibraryBotNotesFooterModel?

    public static var usageCopy: String {
        GoatL10n.sourceText("GOAT Bot uses notes from its next conversation session. Notes are shared with Slack and iMessage.")
    }
    public static var emptyTitle: String { GoatL10n.sourceText("No notes yet") }
    public static var truncatedCopy: String { GoatL10n.sourceText("Showing the newest bot notes only.") }

    public static func emptyDetail(botName: String = "GOAT Bot") -> String {
        GoatL10n.sourceText("Ask \(botName) to remember a standing rule.")
    }

    public static func offlineCopy(botName: String = "GOAT Bot") -> String {
        GoatL10n.sourceText("Notes are unavailable while \(botName) is offline.")
    }

    public init(
        connected: Bool,
        botName: String = "GOAT Bot",
        notes: [String] = [],
        onOpenNotes: (() -> Void)? = nil
    ) {
        self.connected = connected
        self.botName = botName
        self.staticNotes = notes
        self.onOpenNotes = onOpenNotes
        _model = State(initialValue: nil)
    }

    public init(
        machineID: String,
        client: any GoatLibraryClientProtocol,
        connected: Bool,
        botName: String = "GOAT Bot",
        botID: String = "",
        onOpenNotes: (() -> Void)? = nil
    ) {
        self.connected = connected
        self.botName = botName
        self.staticNotes = []
        self.onOpenNotes = onOpenNotes
        _model = State(initialValue: LibraryBotNotesFooterModel(client: client, machineID: machineID, botID: botID))
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 8) {
                GoatBotChipGlyph(kind: .book, size: 16)
                    .foregroundStyle(palette.iconMuted.color)
                    .padding(.top, 2)
                    .accessibilityHidden(true)

                Text(Self.usageCopy)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }

            if !connected {
                Text(Self.offlineCopy(botName: botName))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            } else if let model {
                liveNotesBody(model)
            } else {
                staticNotesBody
            }

            if let onOpenNotes {
                Button(action: onOpenNotes) {
                    HStack(spacing: 6) {
                        Image(systemName: "note.text")
                            .font(.system(size: 14, weight: .medium))
                            .accessibilityHidden(true)
                        Text(GoatL10n.sourceText("Open Notes"))
                            .font(.subheadline.weight(.medium))
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityHidden(true)
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 14)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .librarySurface(palette, radius: 14)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("library-open-notes-button")
            }
        }
        .padding(.vertical, 8)
        .task(id: connected) {
            if let model {
                await model.load(connected: connected)
            }
        }
    }

    @ViewBuilder
    private func liveNotesBody(_ model: LibraryBotNotesFooterModel) -> some View {
        switch model.loadState {
        case .idle, .loading:
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(GoatL10n.sourceText("Loading notes…"))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        case .failed(let message):
            VStack(alignment: .leading, spacing: 8) {
                Text(message)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.danger.color)
                LibraryCapsuleButton(GoatL10n.sourceText("Try again")) {
                    Task { await model.load(connected: connected) }
                }
            }
        case .loaded:
            let current = model.currentNotes
            let replaced = model.replacedNotes
            if model.isTruncated {
                Text(Self.truncatedCopy)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if current.isEmpty {
                emptyNotesView
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(current.enumerated()), id: \.element.id) { index, entry in
                        if index > 0 {
                            Rectangle()
                                .fill(palette.hairlineColor)
                                .frame(height: GoatTokens.Layout.hairlineWidth)
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            if let date = entry.date, !date.isEmpty {
                                Text(date)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            Text(entry.text)
                                .font(GoatTokens.Typography.body)
                                .foregroundStyle(palette.foreground.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            if !replaced.isEmpty {
                Button {
                    model.showReplacedNotes.toggle()
                } label: {
                    Text(model.showReplacedNotes ? GoatL10n.sourceText("Hide replaced notes") : GoatL10n.sourceText("Show replaced notes (\(replaced.count))"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                }
                .buttonStyle(.plain)
                if model.showReplacedNotes {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(replaced) { entry in
                            Text(entry.text)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var staticNotesBody: some View {
        if staticNotes.isEmpty {
            emptyNotesView
        } else {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(staticNotes.enumerated()), id: \.offset) { index, note in
                    if index > 0 {
                        Rectangle()
                            .fill(palette.hairlineColor)
                            .frame(height: GoatTokens.Layout.hairlineWidth)
                    }
                    Text(note)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    private var emptyNotesView: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(Self.emptyTitle)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
            Text(Self.emptyDetail(botName: botName))
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, 6)
        .accessibilityIdentifier("library-bot-notes-empty")
    }
}
