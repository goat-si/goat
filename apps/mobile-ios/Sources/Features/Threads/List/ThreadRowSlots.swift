import SwiftUI

/// Where the computer's layout puts the parts of a thread row (`layout.sidebarRowSlots`, Android ThreadRowSlots.kt).
public struct ThreadRowSlots: Hashable, Sendable {
    public enum Item: String, CaseIterable, Sendable {
        case projectIcon, projectName, title, environment, pullRequest, agents, time, spacer
    }

    public struct Part: Hashable, Sendable {
        var item: Item
        /// `title:wrap`: the title may take two lines.
        var wraps = false
    }

    public struct Line: Hashable, Sendable {
        var parts: [Part]
        /// `keep`: the line keeps its height when none of its parts has something to show.
        var keepsHeight = false
    }

    /// Today's lines, for an arrangement that only hides.
    private static let stock: [[Item]] = [
        [.agents, .title, .spacer, .time],
        [.projectIcon, .projectName, .spacer, .pullRequest, .environment],
        [],
    ]
    private static let names = ["top", "middle", "bottom"]
    private static let maximumSpacers = 6
    private static let maximumEntries = 64

    /// The lines to draw, top to bottom. The title is always in one of them. A status is no part: it always ends the first
    /// line, because a person has to see that a thread waits for them.
    let lines: [Line]

    func draws(_ item: Item) -> Bool { lines.contains { $0.parts.contains { $0.item == item } } }

    /// Nil when there is no arrangement a phone can draw, and the row is today's. Items of the desktop row are skipped, and an
    /// item no line names is not drawn, as on the web.
    init?(_ value: Any?) {
        guard let value = value as? [String: Any] else { return nil }
        func entries(_ key: String) -> [String] { ((value[key] as? [Any]) ?? []).prefix(Self.maximumEntries).compactMap { $0 as? String } }
        func part(_ entry: String) -> Part? {
            let words = entry.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            return words.first.flatMap(Item.init(rawValue:)).map { Part(item: $0, wraps: $0 == .title && words.last == "wrap") }
        }
        let hidden = Set(entries("hidden").compactMap(part).map(\.item)).subtracting([.title, .spacer])
        let kept = Set(entries("keep"))
        var placed = hidden
        var spacers = 0
        var lines = Self.names.map { name in
            entries(name).compactMap(part).filter { part in
                guard part.item == .spacer else { return placed.insert(part.item).inserted }
                spacers += 1
                return spacers <= Self.maximumSpacers
            }
        }
        if !lines.joined().contains(where: { $0.item != .spacer }) {
            guard !hidden.isEmpty else { return nil }
            lines = Self.stock.map { $0.filter { !hidden.contains($0) }.map { Part(item: $0) } }
        } else if !placed.contains(.title) {
            lines[1].insert(Part(item: .title), at: 0)
        }
        self.lines = zip(Self.names, lines).map { Line(parts: $1, keepsHeight: $0 != "top" && kept.contains($0)) }
            .filter { $0.keepsHeight || $0.parts.contains { $0.item != .spacer } }
    }
}

private struct ThreadRowSlotsKey: EnvironmentKey {
    static let defaultValue: ThreadRowSlots? = nil
}

extension EnvironmentValues {
    /// The arrangement of the computer the app follows, nil for today's rows.
    var threadRowSlots: ThreadRowSlots? {
        get { self[ThreadRowSlotsKey.self] }
        set { self[ThreadRowSlotsKey.self] = newValue }
    }
}
