import Foundation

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

/// `[@App · Title](app:bundle:window)`, the link the web writes for a window. A draft holds it as it is sent.
enum ComposerWindowLink {
    /// The target of the link, for the patterns of the serializers.
    static let targetPattern = #"app:[^\s():]{1,512}:[^\s():]{1,64}"#

    struct Target: Equatable {
        let appBundleID, windowID: String
        let appName, title: String?
        var seed: String { "\(appBundleID):\(windowID)" }
    }

    static func make(appName: String, bundleID: String, window: ComposerDesktopWindow) -> String {
        func label(_ text: String) -> String {
            text.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")").replacingOccurrences(of: "`", with: "'")
                .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
        }
        let name = String(label("\(appName) · \(window.title)").prefix(ComposerContextSerializer.maxContextLabelChars))
        return "[@\(name)](\(ComposerContextWireSerializer.appLinkTarget(bundleID)):\(window.id))"
    }

    static func parse(href: String, label: String) -> Target? {
        let parts = href.split(separator: ":", omittingEmptySubsequences: false).map { $0.removingPercentEncoding ?? String($0) }
        guard parts.count == 3, parts[0] == "app", !parts[1].isEmpty, !parts[2].isEmpty else { return nil }
        let names = (label.hasPrefix("@") ? String(label.dropFirst()) : label).components(separatedBy: " · ")
        let title = names.dropFirst().joined(separator: " · ")
        return Target(
            appBundleID: parts[1], windowID: parts[2], appName: names.first.flatMap { $0.isEmpty ? nil : $0 }, title: title.isEmpty ? nil : title
        )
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

    /// Tab ids can repeat on another computer, and two can differ only in characters a mention cannot hold.
    static func mentionID(tabID: String, scope: String) -> String {
        let hash = "\(scope)\n\(tabID)".utf8.reduce(UInt64(0xcbf2_9ce4_8422_2325)) { ($0 ^ UInt64($1)) &* 0x100_0000_01b3 }
        return ComposerContextWireSerializer.makeMentionID(prefix: "tab", seed: tabID) + "_" + String(hash, radix: 16)
    }

    func lookup(_ mentionID: String) -> Entry? { lock.withLock { entries[mentionID] } }

    /// The address as a markdown link can hold it.
    static func linkTarget(_ url: String) -> String {
        url.replacingOccurrences(of: " ", with: "%20").replacingOccurrences(of: "(", with: "%28").replacingOccurrences(of: ")", with: "%29")
    }
}

extension ComposerMentionSource {
    static func windowCandidates(appName: String, bundleID: String, windows: [ComposerDesktopWindow]) -> [ComposerTriggerCandidate] {
        windows.map { window in
            ComposerTriggerCandidate(
                id: "window:\(bundleID):\(window.id)", kind: .window, title: window.title, subtitle: appName, symbol: "macwindow", aliases: [],
                action: .insert(ComposerWindowLink.make(appName: appName, bundleID: bundleID, window: window))
            )
        }
    }

    /// The open tabs of an agent that have an address, as on the web. `scope` is the thread that has them open.
    static func tabCandidates(_ tabs: [RemoteBrowserTab], scope: String, registry: ComposerTabMentionRegistry = .shared) -> [ComposerTriggerCandidate] {
        tabs.compactMap { tab in
            guard tab.owner == .agent, let url = tab.url, !url.isEmpty, url.count <= ComposerContextSerializer.maxContextFieldChars else { return nil }
            let title = tab.title ?? url, mentionID = ComposerTabMentionRegistry.mentionID(tabID: tab.id, scope: scope)
            registry.register(.init(tabID: tab.id, title: title, url: url), mentionID: mentionID)
            let label = title.replacingOccurrences(of: "[", with: "(").replacingOccurrences(of: "]", with: ")").replacingOccurrences(of: "`", with: "'")
                .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).prefix(ComposerContextSerializer.maxContextLabelChars)
            return ComposerTriggerCandidate(
                id: "tab:\(tab.id)", kind: .tab, title: title, subtitle: url, symbol: "globe", aliases: [],
                action: .insert("[\(label)](goat-context://v1/tab/\(mentionID))")
            )
        }
    }

    /// The threads picked before, which a bare `@` lists as recent.
    static func recentThreadCandidates(_ threads: [ThreadSummary], picks: ComposerMentionPicks, excludingThreadID: String? = nil) -> [ComposerTriggerCandidate] {
        let picked = Set(picks.place(driver: nil).usage.map(\.id))
        return threadCandidates(threads.filter { picked.contains("thread:\($0.id)") }, excludingThreadID: excludingThreadID)
    }
}
