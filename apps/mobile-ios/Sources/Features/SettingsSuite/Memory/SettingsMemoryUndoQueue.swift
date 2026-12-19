import Foundation

/// Mirrors apps/mobile/src/features/settings/memoryUndoQueue.ts:1-59.
public struct SettingsMemoryQueuedUndo: Equatable, Sendable {
    public let environmentID: String
    public let path: String
    public let content: String
    public let deviceID: String
    public let machine: String
    public var failed: Bool

    public init(environmentID: String, path: String, content: String, deviceID: String, machine: String, failed: Bool = false) {
        self.environmentID = environmentID
        self.path = path
        self.content = content
        self.deviceID = deviceID
        self.machine = machine
        self.failed = failed
    }
}

public struct SettingsMemoryUndoNotice: Codable, Equatable, Sendable {
    public let name: String
    public let deviceId: String
    public let machine: String

    public init(name: String, deviceId: String, machine: String) {
        self.name = name
        self.deviceId = deviceId
        self.machine = machine
    }
}

public protocol SettingsMemoryUndoStore: Sendable {
    func getNoticeData(forKey key: String) throws -> Data?
    func setNoticeData(_ data: Data, forKey key: String) throws
    func removeNoticeData(forKey key: String) throws
}

public final class InMemorySettingsMemoryUndoStore: SettingsMemoryUndoStore, @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: Data] = [:]
    public var forcedError: (any Error)?

    public init() {}

    public func getNoticeData(forKey key: String) throws -> Data? {
        try lock.withLock {
            if let forcedError { throw forcedError }
            return values[key]
        }
    }

    public func setNoticeData(_ data: Data, forKey key: String) throws {
        try lock.withLock {
            if let forcedError { throw forcedError }
            values[key] = data
        }
    }

    public func removeNoticeData(forKey key: String) throws {
        try lock.withLock {
            if let forcedError { throw forcedError }
            values.removeValue(forKey: key)
        }
    }
}

public final class UserDefaultsSettingsMemoryUndoStore: SettingsMemoryUndoStore, @unchecked Sendable {
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func getNoticeData(forKey key: String) throws -> Data? {
        defaults.data(forKey: key)
    }

    public func setNoticeData(_ data: Data, forKey key: String) throws {
        defaults.set(data, forKey: key)
    }

    public func removeNoticeData(forKey key: String) throws {
        defaults.removeObject(forKey: key)
    }
}

@MainActor
public final class SettingsMemoryUndoQueue {
    public static let storageKey = "memory-undo-queue"
    public static let shared = SettingsMemoryUndoQueue(store: UserDefaultsSettingsMemoryUndoStore())

    private let store: any SettingsMemoryUndoStore
    private var queued: SettingsMemoryQueuedUndo?
    private var claimed = false

    public init(store: any SettingsMemoryUndoStore) {
        self.store = store
    }

    public func read() -> SettingsMemoryQueuedUndo? { queued }

    public func claim() -> Bool {
        guard !claimed else { return false }
        claimed = true
        return true
    }

    public func release() { claimed = false }

    public func fail() {
        guard var current = queued else { return }
        current.failed = true
        queued = current
    }

    public func forget() {
        queued = nil
    }

    public func queue(_ value: SettingsMemoryQueuedUndo) throws {
        if let existing = queued,
           existing.environmentID != value.environmentID || existing.deviceID != value.deviceID || existing.path != value.path {
            throw GoatCoreError.rpcFailure(message: "A restore is already queued")
        }
        let name = SettingsMemoryV2Helpers.fileDisplayName(for: value.path)
        let notice = SettingsMemoryUndoNotice(name: name, deviceId: value.deviceID, machine: value.machine)
        let encoded = try JSONEncoder().encode(notice)
        try store.setNoticeData(encoded, forKey: Self.storageKey)
        queued = value
    }

    public func clear() throws {
        try store.removeNoticeData(forKey: Self.storageKey)
        queued = nil
    }

    public func takeInterrupted() throws -> SettingsMemoryUndoNotice? {
        guard queued == nil else { return nil }
        guard let data = try store.getNoticeData(forKey: Self.storageKey) else { return nil }
        let decoded = try JSONDecoder().decode(SettingsMemoryUndoNotice.self, from: data)
        try store.removeNoticeData(forKey: Self.storageKey)
        return decoded
    }
}
