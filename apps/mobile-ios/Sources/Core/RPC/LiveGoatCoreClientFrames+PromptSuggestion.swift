import Foundation

extension Notification.Name {
    /// Posted whenever `ThreadPromptSuggestionStore` updates or dismisses a thread's next-prompt suggestion.
    public static let goatLivePromptSuggestionDidChange = Notification.Name("si.goat.native.livePromptSuggestionDidChange")
}

/// Wire model for `HostFrame::PromptSuggestion` (`crates/goat2-contracts/src/prompt_suggestion.rs:15-36`).
/// Non-stored, latest-only suggestion following a completed run.
public struct ThreadPromptSuggestion: Sendable, Equatable, Hashable {
    /// Rust `PROMPT_SUGGESTION_MAX_UTF16 = 160`.
    public static let maxUTF16Units = 160

    public let text: String
    public let sourceRunID: String
    public let generatedAt: String

    public init(text: String, sourceRunID: String, generatedAt: String) {
        self.text = text
        self.sourceRunID = sourceRunID
        self.generatedAt = generatedAt
    }

    /// Matches Rust `PromptSuggestion::text_fits`: non-empty after trim, single line (no `\n`/`\r`),
    /// and at most `160` UTF-16 code units.
    public static func textFits(_ text: String) -> Bool {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        guard !text.contains("\n") && !text.contains("\r") else { return false }
        return text.utf16.count <= maxUTF16Units
    }

    public static func parse(from dict: [String: Any]) -> ThreadPromptSuggestion? {
        guard let text = dict["text"] as? String,
              textFits(text),
              let sourceRunID = (dict["sourceRunId"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines),
              !sourceRunID.isEmpty else {
            return nil
        }
        let generatedAt = (dict["generatedAt"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return ThreadPromptSuggestion(
            text: text,
            sourceRunID: sourceRunID,
            generatedAt: generatedAt
        )
    }
}

/// Bounded, thread-safe store for live `HostFrame::PromptSuggestion` frames keyed by
/// `(environmentID, rawThreadID)` with per-`sourceRunId` dismissal (matching RN
/// `@goat2/client-runtime/goat2/prompt-suggestions`).
public final class ThreadPromptSuggestionStore: @unchecked Sendable {
    public static let shared = ThreadPromptSuggestionStore()
    private static let maxTrackedThreads = 256

    private struct Key: Hashable {
        let environmentID: String
        let rawThreadID: String
    }

    private let lock = NSLock()
    private var suggestionsByKey: [Key: ThreadPromptSuggestion] = [:]
    private var dismissedRunIDByKey: [Key: String] = [:]
    private var keyOrder: [Key] = []

    public init() {}

    public func suggestion(environmentID: String, threadID: String) -> ThreadPromptSuggestion? {
        guard let key = Self.makeKey(environmentID: environmentID, threadID: threadID) else { return nil }
        return lock.withLock { suggestionsByKey[key] }
    }

    public func update(
        environmentID: String,
        threadID: String,
        suggestion: ThreadPromptSuggestion?
    ) {
        guard let key = Self.makeKey(environmentID: environmentID, threadID: threadID) else { return }
        let changed: Bool = lock.withLock {
            if let suggestion {
                if dismissedRunIDByKey[key] == suggestion.sourceRunID {
                    return false
                }
                let previous = suggestionsByKey[key]
                suggestionsByKey[key] = suggestion
                touchKeyLocked(key)
                return previous != suggestion
            } else {
                let removed = suggestionsByKey.removeValue(forKey: key) != nil
                return removed
            }
        }
        if changed {
            postChangeNotification(for: key)
        }
    }

    /// Dismisses the active suggestion for its current `sourceRunID` so re-delivery of the same
    /// run never resurrects the chip, while a subsequent run's suggestion still appears.
    public func dismiss(environmentID: String, threadID: String) {
        guard let key = Self.makeKey(environmentID: environmentID, threadID: threadID) else { return }
        let changed: Bool = lock.withLock {
            guard let existing = suggestionsByKey.removeValue(forKey: key) else { return false }
            dismissedRunIDByKey[key] = existing.sourceRunID
            touchKeyLocked(key)
            return true
        }
        if changed {
            postChangeNotification(for: key)
        }
    }

    public func clear(environmentID: String) {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let removedKeys: [Key] = lock.withLock {
            let matching = suggestionsByKey.keys.filter { $0.environmentID == trimmed }
            for key in matching {
                suggestionsByKey.removeValue(forKey: key)
            }
            dismissedRunIDByKey = dismissedRunIDByKey.filter { $0.key.environmentID != trimmed }
            keyOrder.removeAll { $0.environmentID == trimmed }
            return Array(matching)
        }
        for key in removedKeys {
            postChangeNotification(for: key)
        }
    }

    public func reset() {
        lock.withLock {
            suggestionsByKey.removeAll()
            dismissedRunIDByKey.removeAll()
            keyOrder.removeAll()
        }
    }

    private func touchKeyLocked(_ key: Key) {
        keyOrder.removeAll { $0 == key }
        keyOrder.append(key)
        while keyOrder.count > Self.maxTrackedThreads {
            let evicted = keyOrder.removeFirst()
            suggestionsByKey.removeValue(forKey: evicted)
            dismissedRunIDByKey.removeValue(forKey: evicted)
        }
    }

    private static func makeKey(environmentID: String, threadID: String) -> Key? {
        let parsed = ComposerRemoteThreadIDParser.parse(threadID)
        let raw = parsed.rawThreadID
        guard !raw.isEmpty else { return nil }
        let explicitEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedEnv: String
        if let remoteNode = parsed.remoteNodeID, !remoteNode.isEmpty {
            resolvedEnv = remoteNode
        } else if !explicitEnv.isEmpty {
            resolvedEnv = explicitEnv
        } else if let scopedEnv = parsed.scopedEnvironmentID, !scopedEnv.isEmpty {
            resolvedEnv = scopedEnv
        } else {
            resolvedEnv = "default"
        }
        return Key(environmentID: resolvedEnv, rawThreadID: raw)
    }

    private func postChangeNotification(for key: Key) {
        let info: [String: String] = [
            "environmentId": key.environmentID,
            "threadId": key.rawThreadID,
        ]
        if Thread.isMainThread {
            NotificationCenter.default.post(name: .goatLivePromptSuggestionDidChange, object: self, userInfo: info)
        } else {
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                NotificationCenter.default.post(name: .goatLivePromptSuggestionDidChange, object: self, userInfo: info)
            }
        }
    }
}

/// Weak-reference side-table allowing tests to inject an isolated `ThreadPromptSuggestionStore`
/// on `LiveGoatCoreClientFrames` without adding stored properties outside our owned files.
private final class PromptSuggestionStoreRegistry: @unchecked Sendable {
    static let shared = PromptSuggestionStoreRegistry()

    private struct Entry {
        weak var owner: LiveGoatCoreClientFrames?
        var store: ThreadPromptSuggestionStore
    }

    private let lock = NSLock()
    private var entries: [ObjectIdentifier: Entry] = [:]

    func store(for owner: LiveGoatCoreClientFrames) -> ThreadPromptSuggestionStore {
        let id = ObjectIdentifier(owner)
        return lock.withLock {
            if let entry = entries[id], entry.owner === owner {
                return entry.store
            }
            return .shared
        }
    }

    func setStore(_ store: ThreadPromptSuggestionStore, for owner: LiveGoatCoreClientFrames) {
        let id = ObjectIdentifier(owner)
        lock.withLock {
            entries = entries.filter { $0.value.owner != nil }
            entries[id] = Entry(owner: owner, store: store)
        }
    }
}

extension LiveGoatCoreClientFrames {
    var promptSuggestionStore: ThreadPromptSuggestionStore {
        get { PromptSuggestionStoreRegistry.shared.store(for: self) }
        set { PromptSuggestionStoreRegistry.shared.setStore(newValue, for: self) }
    }

    /// Parses `HostFrame::PromptSuggestion` (`crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs:438-451`).
    func handlePromptSuggestionFrame(_ root: [String: Any], environmentID: String) {
        guard let rawThreadID = (root["threadId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines),
              !rawThreadID.isEmpty else {
            return
        }
        let remoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let targetEnv: String
        if let remoteNode, !remoteNode.isEmpty, MobileWireRoutingBridge.isValidHostEnvironmentID(remoteNode) {
            targetEnv = remoteNode
        } else {
            targetEnv = environmentID
        }

        let rawSuggestion = root["suggestion"]
        if rawSuggestion == nil || rawSuggestion is NSNull {
            promptSuggestionStore.update(environmentID: targetEnv, threadID: rawThreadID, suggestion: nil)
            return
        }
        guard let dict = rawSuggestion as? [String: Any],
              let parsed = ThreadPromptSuggestion.parse(from: dict) else {
            return
        }
        promptSuggestionStore.update(environmentID: targetEnv, threadID: rawThreadID, suggestion: parsed)
    }
}
