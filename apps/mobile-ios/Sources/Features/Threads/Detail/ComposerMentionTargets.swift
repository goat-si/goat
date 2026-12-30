import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// An open window of an app, from `list_desktop_apps`. One without a title has nothing to be found by.
public struct ComposerDesktopWindow: Sendable, Equatable, Hashable, Identifiable {
    public let id: String
    public let title: String

    public init(id: String, title: String) {
        self.id = id
        self.title = title
    }

    static func list(_ raw: Any?) -> [ComposerDesktopWindow] {
        (raw as? [[String: Any]] ?? []).compactMap { window in
            guard let title = (window["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty,
                  let id = LiveGoatCoreClientProjections.uint64Value(window["windowId"]) else { return nil }
            return ComposerDesktopWindow(id: String(id), title: title)
        }
    }
}

/// The tabs offered as mentions. A draft names a tab by its mention, and sending puts the address in.
final class ComposerTabMentionRegistry: @unchecked Sendable {
    static let shared = ComposerTabMentionRegistry()
    private static let maxEntries = 256

    struct Entry: Equatable { let tabID, title, url: String }

    private let lock = NSLock()
    private var entries: [String: Entry] = [:]
    private var order: [String] = []

    func register(_ entry: Entry, mentionID: String) {
        lock.withLock {
            if entries.updateValue(entry, forKey: mentionID) == nil { order.append(mentionID) }
            while order.count > Self.maxEntries { entries.removeValue(forKey: order.removeFirst()) }
        }
    }

    /// Tab ids can repeat on another computer.
    static func mentionID(tabID: String, scope: String) -> String { composerContextMentionId(prefix: "tab", seed: "\(scope)\n\(tabID)") }

    func lookup(_ mentionID: String) -> Entry? { lock.withLock { entries[mentionID] } }
}

extension ComposerMentionSource {
    /// A name the editor can show as it is: a bracket would be escaped, and a backtick would start code.
    static func linkLabel(_ name: String) -> String {
        name.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")").replacingOccurrences(of: "`", with: "'")
    }

    static func windowCandidates(appName: String, bundleID: String, windows: [ComposerDesktopWindow]) -> [ComposerTriggerCandidate] {
        windows.compactMap { window in
            // A draft holds the link as it is sent, `[@App · Title](app:bundle:window)`.
            guard let link = composerFormatContextReference(record: FfiComposerContextRecordInput(
                kind: .window, mentionId: "window", primaryId: window.id, secondaryId: bundleID, label: linkLabel(window.title),
                secondaryLabel: linkLabel(appName), url: nil, browserInstanceId: nil, machineNodeId: nil, machineName: nil, alwaysAttach: true
            )) else { return nil }
            return ComposerTriggerCandidate(
                id: "window:\(bundleID):\(window.id)", kind: .window, title: window.title, subtitle: appName, symbol: "macwindow", aliases: [],
                action: .insert(link)
            )
        }
    }

    /// The open tabs of an agent that have an address, as on the web. `scope` is the thread that has them open.
    static func tabCandidates(_ tabs: [RemoteBrowserTab], scope: String, registry: ComposerTabMentionRegistry = .shared) -> [ComposerTriggerCandidate] {
        tabs.compactMap { tab in
            guard tab.owner == .agent, let url = tab.url, !url.isEmpty, url.unicodeScalars.count <= 2048 else { return nil }
            let title = tab.title ?? url, mentionID = ComposerTabMentionRegistry.mentionID(tabID: tab.id, scope: scope)
            registry.register(.init(tabID: tab.id, title: title, url: url), mentionID: mentionID)
            guard let link = composerSerializeTabLink(title: linkLabel(title), mentionId: mentionID) else { return nil }
            return ComposerTriggerCandidate(
                id: "tab:\(tab.id)", kind: .tab, title: title, subtitle: url, symbol: "globe", aliases: [],
                action: .insert(link)
            )
        }
    }

    /// The threads picked before, which a bare `@` lists as recent.
    static func recentThreadCandidates(_ threads: [ThreadSummary], picks: ComposerMentionPicks, excludingThreadID: String? = nil) -> [ComposerTriggerCandidate] {
        let picked = Set(picks.place(driver: nil).usage.map(\.id))
        return threadCandidates(threads.filter { picked.contains("thread:\($0.id)") }, excludingThreadID: excludingThreadID)
    }
}
