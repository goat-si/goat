import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Origin machine reference for a remote mentioned thread (`crates/goat2-contracts/src/context.rs` & `machine.rs`).
public struct ComposerContextWireMachine: Sendable, Equatable, Hashable {
    public let nodeID: String
    public let name: String

    public init(nodeID: String, name: String) {
        self.nodeID = nodeID
        self.name = name
    }

    public var wireObject: [String: Any]? {
        let trimmedNode = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        let scalars = Array(trimmedNode.unicodeScalars)
        // `crates/goat2-contracts/src/machine.rs:248-254`: `^[A-Za-z0-9][A-Za-z0-9._-]*$`, 1..=256 scalars.
        guard let first = scalars.first,
              scalars.count <= 256,
              Self.isASCIIAlphaNumeric(first),
              scalars.allSatisfy({
                  Self.isASCIIAlphaNumeric($0) || $0 == "_" || $0 == "-" || $0 == "."
              })
        else { return nil }
        let cleanedName = ComposerContextWireSerializer.sanitizeMachineName(name)
        return ["nodeId": trimmedNode, "name": cleanedName.isEmpty ? trimmedNode : cleanedName]
    }

    private static func isASCIIAlphaNumeric(_ scalar: Unicode.Scalar) -> Bool {
        ("a"..."z").contains(scalar) || ("A"..."Z").contains(scalar) || ("0"..."9").contains(scalar)
    }
}

/// Typed representation of a Rust `ComposerContextRecord` (`crates/goat2-contracts/src/context.rs`).
public enum ComposerContextWireRecord: Sendable, Equatable, Hashable {
    case app(mentionID: String, appBundleID: String, name: String?)
    case window(mentionID: String, appBundleID: String, windowID: String, appName: String?, title: String?)
    case thread(mentionID: String, threadID: String, title: String?, machine: ComposerContextWireMachine?, bot: CrossThreadBot? = nil)
    case bot(mentionID: String, botID: String, name: String?)

    public var mentionID: String {
        switch self {
        case .app(let id, _, _), .window(let id, _, _, _, _), .thread(let id, _, _, _, _), .bot(let id, _, _):
            return id
        }
    }

    public var wireDictionary: [String: Any] {
        switch self {
        case .app(let mentionID, let bundleID, let name):
            var dict: [String: Any] = [
                "kind": "app",
                "mentionId": mentionID,
                "appBundleId": bundleID,
            ]
            if let name, !name.isEmpty { dict["name"] = name }
            return dict
        case .window(let mentionID, let bundleID, let windowID, let appName, let title):
            return ComposerWireContextRecord.window(
                mentionID: mentionID, appBundleID: bundleID, windowID: windowID, appName: appName, title: title
            ).wireDictionary()
        case .thread(let mentionID, let threadID, let title, let machine, let bot):
            var dict: [String: Any] = [
                "kind": "thread",
                "mentionId": mentionID,
                "threadId": threadID,
            ]
            if let title, !title.isEmpty { dict["title"] = title }
            if let machineObj = machine?.wireObject { dict["machine"] = machineObj }
            if let bot {
                dict["botId"] = bot.botID
                dict["botName"] = ComposerContextWireSerializer.sanitizeLabel(bot.name)
            }
            return dict
        case .bot(let mentionID, let botID, let name):
            var dict: [String: Any] = [
                "kind": "bot",
                "mentionId": mentionID,
                "botId": botID,
            ]
            if let name, !name.isEmpty { dict["name"] = name }
            return dict
        }
    }
}

/// Prepared wire payload returned by `ComposerContextWireSerializer.prepareForSend`.
public struct ComposerContextWirePrepared: Sendable, Equatable {
    public let text: String
    public let typedRecords: [ComposerContextWireRecord]

    public var contextRecords: [[String: Any]] {
        typedRecords.map(\.wireDictionary)
    }

    public init(text: String, typedRecords: [ComposerContextWireRecord]) {
        self.text = text
        self.typedRecords = typedRecords
    }
}
