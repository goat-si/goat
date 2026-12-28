import Foundation

// MARK: - Rust Wire `ComposerContextRecord` (`crates/goat2-contracts/src/context.rs`)

/// Structured context record serialized into `contextRecords` on `send_input` & `create_side_chat`.
public struct ComposerWireContextRecord: Sendable, Equatable, Hashable {
    public enum Kind: String, Sendable, Equatable, Hashable { case app, window, tab, thread }

    public struct MachineRef: Sendable, Equatable, Hashable {
        public let nodeID: String
        public let name: String
        public init(nodeID: String, name: String) { self.nodeID = nodeID; self.name = name }
    }

    public let kind: Kind
    public let mentionID: String
    public let appBundleID: String?
    public let name: String?
    public let threadID: String?
    public let title: String?
    public let machine: MachineRef?
    /// The bot whose own chat this thread is, when it was picked as a bot. The host reads it for display only.
    public var botID: String?
    public var botName: String?
    var windowID, tabID, url: String?

    public static func app(mentionID: String, appBundleID: String, name: String?) -> ComposerWireContextRecord {
        ComposerWireContextRecord(
            kind: .app, mentionID: mentionID, appBundleID: appBundleID, name: name,
            threadID: nil, title: nil, machine: nil
        )
    }

    public static func thread(
        mentionID: String, threadID: String, title: String?, machine: MachineRef? = nil, botID: String? = nil, botName: String? = nil
    ) -> ComposerWireContextRecord {
        ComposerWireContextRecord(
            kind: .thread, mentionID: mentionID, appBundleID: nil, name: nil,
            threadID: threadID, title: title, machine: machine, botID: botID, botName: botName
        )
    }

    /// `name` is the app and `title` the window.
    static func window(mentionID: String, appBundleID: String, windowID: String, appName: String?, title: String?) -> ComposerWireContextRecord {
        var record = ComposerWireContextRecord(
            kind: .window, mentionID: mentionID, appBundleID: appBundleID, name: appName, threadID: nil, title: title, machine: nil
        )
        record.windowID = windowID
        return record
    }

    static func tab(mentionID: String, tabID: String, title: String?, url: String) -> ComposerWireContextRecord {
        var record = ComposerWireContextRecord(
            kind: .tab, mentionID: mentionID, appBundleID: nil, name: nil, threadID: nil, title: title, machine: nil
        )
        record.tabID = tabID
        record.url = url
        return record
    }

    public func wireDictionary() -> [String: Any] {
        switch kind {
        case .app:
            var dict: [String: Any] = ["kind": "app", "mentionId": mentionID, "appBundleId": appBundleID ?? ""]
            if let name, !name.isEmpty { dict["name"] = name }
            return dict
        case .window:
            var dict: [String: Any] = ["kind": "window", "mentionId": mentionID, "appBundleId": appBundleID ?? "", "windowId": windowID ?? ""]
            if let name, !name.isEmpty { dict["appName"] = name }
            if let title, !title.isEmpty { dict["windowTitle"] = title }
            return dict
        case .tab:
            var dict: [String: Any] = ["kind": "tab", "mentionId": mentionID, "tabId": tabID ?? ""]
            if let title, !title.isEmpty { dict["title"] = title }
            if let url { dict["url"] = url }
            return dict
        case .thread:
            var dict: [String: Any] = ["kind": "thread", "mentionId": mentionID, "threadId": threadID ?? ""]
            if let title, !title.isEmpty { dict["title"] = title }
            if let machine { dict["machine"] = ["nodeId": machine.nodeID, "name": machine.name] }
            if let botID { dict["botId"] = botID }
            if let botName { dict["botName"] = botName }
            return dict
        }
    }
}
