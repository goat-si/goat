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
public final class UserDefaultsBotPinStore: BotPinStore, @unchecked Sendable {
    public static let storageKey = "goat.bots-pinned.v1"
    public static let orderKey = "goat.bots-pinned.v1.order"
    public static let maxComputers = 64

    private let defaults: UserDefaults
    private let lock = NSLock()
    private var cachedEntries: [PinEntry]?
    private var cachedByComputer: [String: [String]] = [:]

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func pinnedIDs(for computer: String) -> [String]? {
        lock.withLock {
            ensureLoadedLocked()
            return cachedByComputer[computer]
        }
    }

    public func setPinnedIDs(_ ids: [String], for computer: String) {
        let entriesToWrite: [PinEntry] = lock.withLock {
            ensureLoadedLocked()
            var entries = (cachedEntries ?? []).filter { $0.computer != computer }
            entries.append(PinEntry(computer: computer, ids: ids))
            if entries.count > Self.maxComputers {
                let overflow = entries.count - Self.maxComputers
                for removed in entries.prefix(overflow) {
                    cachedByComputer.removeValue(forKey: removed.computer)
                }
                entries.removeFirst(overflow)
            }
            cachedEntries = entries
            cachedByComputer[computer] = ids
            return entries
        }
        write(entriesToWrite)
    }

    private struct PinEntry {
        var computer: String
        var ids: [String]
    }

    private func ensureLoadedLocked() {
        guard cachedEntries == nil else { return }
        let entries = readFromDefaults()
        cachedEntries = entries
        var lookup: [String: [String]] = [:]
        lookup.reserveCapacity(entries.count)
        for entry in entries {
            lookup[entry.computer] = entry.ids
        }
        cachedByComputer = lookup
    }

    /// Unreadable storage reads as no choice made yet (mobileBotPinned.ts:26-36).
    private func readFromDefaults() -> [PinEntry] {
        guard let data = storedData(),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return [] }
        let stored = defaults.stringArray(forKey: Self.orderKey) ?? []
        let ordered = stored.filter { object[$0] != nil }
        let orderedSet = Set(ordered)
        let unordered = object.keys.filter { !orderedSet.contains($0) }.sorted()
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
        object.reserveCapacity(entries.count)
        for entry in entries { object[entry.computer] = entry.ids }
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
        defaults.set(data, forKey: Self.storageKey)
        defaults.set(entries.map(\.computer), forKey: Self.orderKey)
    }
}

/// Per-computer hidden member bots for the collapsible `"Hidden bots (N)"` roster section
/// (RN `MobileBotRosterView.tsx:270-296`).
public protocol BotHiddenStore: AnyObject {
    func hiddenIDs(for computer: String) -> [String]
    func setHiddenIDs(_ ids: [String], for computer: String)
}

public final class UserDefaultsBotHiddenStore: BotHiddenStore, @unchecked Sendable {
    public static let storageKey = "goat.bots-hidden.v1"

    private let defaults: UserDefaults
    private let lock = NSLock()
    private var cachedByComputer: [String: [String]]?

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func hiddenIDs(for computer: String) -> [String] {
        lock.withLock {
            ensureLoadedLocked()
            return cachedByComputer?[computer] ?? []
        }
    }

    public func setHiddenIDs(_ ids: [String], for computer: String) {
        let encoded: Data? = lock.withLock {
            ensureLoadedLocked()
            var map = cachedByComputer ?? [:]
            if ids.isEmpty {
                map.removeValue(forKey: computer)
            } else {
                map[computer] = ids
            }
            cachedByComputer = map
            return try? JSONSerialization.data(withJSONObject: map, options: [.sortedKeys])
        }
        if let encoded {
            defaults.set(encoded, forKey: Self.storageKey)
        }
    }

    private func ensureLoadedLocked() {
        guard cachedByComputer == nil else { return }
        guard let data = defaults.data(forKey: Self.storageKey),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            cachedByComputer = [:]
            return
        }
        var map: [String: [String]] = [:]
        for (key, value) in object {
            if let list = value as? [Any] {
                map[key] = list.compactMap { $0 as? String }
            }
        }
        cachedByComputer = map
    }
}
