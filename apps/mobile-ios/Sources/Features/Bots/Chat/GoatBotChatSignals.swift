import Foundation

/// A request the host has open on the chat, as its log records it. The typed approval binds these exact fields.
public struct GoatBotOpenRequest: Sendable, Equatable {
    public let requestID: String
    public let kind: String
    public let summary: String
    public let context: String?
    public let itemID: String?
    public let expiresAt: String?
    public let openedAt: String?
    public let namesComputerUseApp: Bool
    /// The approval card this request draws, to check it is the one on screen.
    let card: GoatBotApproval?

    init?(wire request: [String: Any], openedAt: String?) {
        guard let requestID = request["requestId"] as? String, !requestID.isEmpty else { return nil }
        self.requestID = requestID
        kind = (request["kind"] as? String) ?? ""
        summary = (request["summary"] as? String) ?? ""
        context = request["context"] as? String
        itemID = request["itemId"] as? String
        expiresAt = request["expiresAt"] as? String
        self.openedAt = openedAt
        namesComputerUseApp = request["computerUseApp"].map { !($0 is NSNull) } ?? false
        card = GoatBotPageProjection.parseOpenApproval(request, isCheckpoint: false, canOperate: true)
    }
}

/// The facts of a bot chat's log its rows do not carry: the watchdog's stall notices and the raw open requests.
public struct GoatBotChatSignals: Sendable, Equatable {
    public var stallNotices: [BotWorkStallNotice] = []
    public var openRequests: [GoatBotOpenRequest] = []
    /// The machine that answers for this chat.
    public var environmentID: String?
    /// Only an owner-paired phone answers an approval from chat, and only on the bot's own machine (host `chat_approval.rs`).
    public var canAnswerFromChat = false

    public init() {}

    /// Folds the log page in order (`queueFold.ts:271-288`): a checkpoint restarts the open requests, an opened one joins,
    /// a resolved one leaves.
    static func parse(pageJSON: String?) -> GoatBotChatSignals {
        var signals = GoatBotChatSignals()
        for line in GoatBotPageProjection.preparePage(pageJSON: pageJSON).entries {
            switch line["type"] as? String {
            case "user.notified":
                if let notice = stallNotice(line) { signals.stallNotices.append(notice) }
            case "checkpoint":
                guard let open = (line["fold"] as? [String: Any])?["openRequests"] as? [[String: Any]] else { continue }
                signals.openRequests = open.compactMap { GoatBotOpenRequest(wire: $0, openedAt: $0["openedAt"] as? String) }
            case "request.opened":
                signals.open(line)
            case "request.resolved":
                let resolved = line["requestId"] as? String
                signals.openRequests.removeAll { $0.requestID == resolved }
            default:
                continue
            }
        }
        return signals
    }

    private mutating func open(_ line: [String: Any]) {
        guard let request = GoatBotOpenRequest(wire: line, openedAt: line["at"] as? String) else { return }
        guard let index = openRequests.firstIndex(where: { $0.requestID == request.requestID }) else {
            openRequests.append(request)
            return
        }
        // A request reopened after a restart keeps its first opening time; any other repeat changes nothing.
        guard line["responseMode"] as? String == "message", line["resumedAfterRestart"] as? Bool == true,
              let reopened = GoatBotOpenRequest(wire: line, openedAt: openRequests[index].openedAt) else { return }
        openRequests[index] = reopened
    }

    private static func stallNotice(_ line: [String: Any]) -> BotWorkStallNotice? {
        guard line["source"] as? String == "watchdog", let stall = line["stall"] as? [String: Any],
              let threadID = stall["threadId"] as? String, !threadID.isEmpty,
              let runID = stall["runId"] as? String, !runID.isEmpty,
              let lastActivityAt = stall["lastActivityAt"] as? String, !lastActivityAt.isEmpty else { return nil }
        return BotWorkStallNotice(threadID: threadID, runID: runID, lastActivityAt: lastActivityAt, title: "")
    }
}

extension GoatBotFullViewModel {
    /// The workspace client's bot work calls. The route hands the chat that client as `liveVoiceClient`
    /// (`GoatBotRouteScreen.swift:95`), and every shipping client provides both. Preview clients provide neither.
    var botWorkClient: (any GoatBotWorkClientProtocol)? { liveVoiceClient as? any GoatBotWorkClientProtocol }
}
