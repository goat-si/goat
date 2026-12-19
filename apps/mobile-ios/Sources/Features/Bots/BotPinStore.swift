import Foundation

/// Per-computer bot pins (apps/mobile/src/features/goat-bot/mobileBotPinned.ts:7-63).
/// Nil is no choice yet. An empty list is an explicit choice and stays empty.
public protocol BotPinStore: AnyObject {
    func pinnedIDs(for computer: String) -> [String]?
    func setPinnedIDs(_ ids: [String], for computer: String)
}

/// Stores the RN shape, a JSON object `{computer: [botIds]}` under `goat.bots-pinned.v1`, written and read with
/// `JSONSerialization` so any id round-trips. RN keeps the newest computer last and drops the oldest past 64
/// (mobileBotPinned.ts:52-63); a JSON object has no order once parsed, so that recency lives in a second key.
public final class UserDefaultsBotPinStore: BotPinStore {
    public static let storageKey = "goat.bots-pinned.v1"
    public static let orderKey = "goat.bots-pinned.v1.order"
    public static let maxComputers = 64

    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func pinnedIDs(for computer: String) -> [String]? {
        read().first { $0.computer == computer }?.ids
    }

    public func setPinnedIDs(_ ids: [String], for computer: String) {
        var entries = read().filter { $0.computer != computer }
        entries.append(PinEntry(computer: computer, ids: ids))
        if entries.count > Self.maxComputers {
            entries.removeFirst(entries.count - Self.maxComputers)
        }
        write(entries)
    }

    private struct PinEntry {
        var computer: String
        var ids: [String]
    }

    /// Unreadable storage reads as no choice made yet (mobileBotPinned.ts:26-36).
    private func read() -> [PinEntry] {
        guard let data = storedData(),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return [] }
        let stored = defaults.stringArray(forKey: Self.orderKey) ?? []
        let ordered = stored.filter { object[$0] != nil }
        let unordered = object.keys.filter { !ordered.contains($0) }.sorted()
        return (unordered + ordered).compactMap { key in
            guard let values = object[key] as? [Any] else { return nil }
            return PinEntry(computer: key, ids: values.compactMap { $0 as? String })
        }
    }

    private func storedData() -> Data? {
        if let data = defaults.data(forKey: Self.storageKey) { return data }
        return defaults.string(forKey: Self.storageKey).flatMap { $0.data(using: .utf8) }
    }

    private func write(_ entries: [PinEntry]) {
        var object: [String: [String]] = [:]
        for entry in entries { object[entry.computer] = entry.ids }
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
        defaults.set(data, forKey: Self.storageKey)
        defaults.set(entries.map(\.computer), forKey: Self.orderKey)
    }
}
