// What a person can answer on the Live Activity, and what the app checks before it sends the answer.

import Foundation

/// The one request a card can answer. `text` is all the person sees of it before they answer.
public struct AgentActivityApproval: Codable, Hashable, Sendable {
    /// The Inbox item as its computer lists it.
    public var itemID: String
    public var text: String

    public init(itemID: String, text: String) {
        self.itemID = itemID
        self.text = text
    }
}

/// A tap on the card. It carries what the card showed, so the app can compare that with the computer.
public enum LiveActivityAction: Equatable, Sendable {
    case answer(environmentID: String, threadID: String, shown: AgentActivityApproval, approve: Bool)
    case stop(environmentID: String, threadID: String, runID: String)

    /// Approve and Deny share a key: a request gets one answer from the card.
    var key: String {
        switch self {
        case .answer(let environmentID, _, let shown, _): Self.answerKey(environmentID: environmentID, itemID: shown.itemID)
        case .stop(let environmentID, _, let runID): Self.stopKey(environmentID: environmentID, runID: runID)
        }
    }

    var environmentID: String {
        switch self {
        case .answer(let environmentID, _, _, _), .stop(let environmentID, _, _): environmentID
        }
    }

    var threadID: String {
        switch self {
        case .answer(_, let threadID, _, _), .stop(_, let threadID, _): threadID
        }
    }

    static func answerKey(environmentID: String, itemID: String) -> String { "answer\u{0}\(environmentID)\u{0}\(itemID)" }
    static func stopKey(environmentID: String, runID: String) -> String { "stop\u{0}\(environmentID)\u{0}\(runID)" }
}

/// Nothing was sent. The card offers only to open the thread after that.
struct LiveActivityActionRefusal: Error {}

/// The taps this process has taken. A tap that failed counts too: whether the computer got it is not always known, and a
/// Deny must not follow an Approve that may have arrived. The app itself still answers the request.
final class LiveActivityActionLedger: @unchecked Sendable {
    private let lock = NSLock()
    private var taken: Set<String> = []

    func claim(_ key: String) -> Bool { lock.withLock { taken.insert(key).inserted } }
    func has(_ key: String) -> Bool { lock.withLock { taken.contains(key) } }
}

enum LiveActivityApprovalPolicy {
    /// Longer requests are read in the app.
    static let maxTextLength = 160

    /// The request a card may answer: the thread's only open one, for this person, on a computer the phone is paired with, and
    /// short enough to be shown whole.
    static func approval(
        in items: [InboxDecisionItem], environmentID: String, threadID: String
    ) -> (item: InboxDecisionItem, approval: AgentActivityApproval)? {
        let waiting = items.filter { $0.machineID == environmentID && HostScopedThreadID.rawThreadID(from: $0.threadID) == threadID }
        guard waiting.count == 1, let item = waiting.first,
              HostScopedThreadID.environmentID(from: item.threadID) == environmentID,
              item.kind == .approval, let request = item.approval, request.isLive,
              item.canOperate, !item.isPaused, !item.isIncomplete, !item.routedToParent, !item.requiresBiometricApproval,
              request.options.contains(where: { $0.decision == .accept }), request.options.contains(where: { $0.decision == .decline }),
              let text = text(of: item)
        else { return nil }
        return (item, AgentActivityApproval(itemID: item.id, text: text))
    }

    /// Stands for a line break, so a second command cannot look like the end of the first.
    private static let lineBreak: Character = "⏎"

    /// Everything the computer sent about the request, or nil when the card cannot show them all as they are.
    static func text(of item: InboxDecisionItem) -> String? {
        // Foundation's own set also drops characters that are not drawn, and those must be refused below.
        let blank = CharacterSet(charactersIn: " \t\r\n")
        var parts: [String] = []
        for field in [
            item.title, item.summary, item.approval?.detail, item.approval?.reason, item.approval?.appName,
            item.approval?.externalSendWarning, item.escalation?.reason,
        ] {
            guard let part = field?.trimmingCharacters(in: blank), !part.isEmpty else { continue }
            let lines = part.split(separator: "\n", omittingEmptySubsequences: false)
            guard !part.contains(lineBreak), lines.allSatisfy({ $0.unicodeScalars.allSatisfy(isVisible) }) else { return nil }
            let shown = lines.joined(separator: " \(lineBreak) ")
            if !parts.contains(shown) { parts.append(shown) }
        }
        let text = parts.joined(separator: " · ")
        return text.isEmpty || text.unicodeScalars.count > maxTextLength ? nil : text
    }

    /// False for control characters, and for characters that are not drawn or that turn the reading direction around.
    static func isVisibleScalar(_ scalar: Unicode.Scalar) -> Bool {
        if scalar.properties.isDefaultIgnorableCodePoint { return false }
        switch scalar.properties.generalCategory {
        case .control, .format, .lineSeparator, .paragraphSeparator, .privateUse, .surrogate, .unassigned: return false
        default: return true
        }
    }

    private static func isVisible(_ scalar: Unicode.Scalar) -> Bool { isVisibleScalar(scalar) }
}

/// What decides which buttons a card gets.
struct LiveActivityCardContext: Sendable {
    /// The person lets this phone show the text of alerts while it is locked.
    var showsRequestText = false
    var runID: @Sendable (_ environmentID: String, _ threadID: String) -> String? = { _, _ in nil }
    /// The computer has open requests that this phone does not list.
    var hidesRequests: @Sendable (_ environmentID: String) -> Bool = { _ in false }
    var isTaken: @Sendable (_ key: String) -> Bool = { _ in false }

    static let none = LiveActivityCardContext()

    func approval(in items: [InboxDecisionItem], environmentID: String, threadID: String) -> AgentActivityApproval? {
        guard showsRequestText,
              let found = LiveActivityApprovalPolicy.approval(in: items, environmentID: environmentID, threadID: threadID),
              !isTaken(LiveActivityAction.answerKey(environmentID: environmentID, itemID: found.item.id)),
              !hidesRequests(environmentID)
        else { return nil }
        return found.approval
    }

    func stoppableRunID(environmentID: String, threadID: String) -> String? {
        runID(environmentID, threadID).flatMap { isTaken(LiveActivityAction.stopKey(environmentID: environmentID, runID: $0)) ? nil : $0 }
    }
}

/// The live client, as far as the card needs it.
protocol LiveActivityActionServing: Sendable {
    func liveActivityRunID(environmentID: String, threadID: String) -> String?
    func hidesInboxRequests(environmentID: String) -> Bool
    func isAttached(environmentID: String) -> Bool
    /// Asks the computer again and sends the action only when the card still showed the truth. `willSend` runs right before
    /// that and can still stop it.
    func performLiveActivityAction(_ action: LiveActivityAction, willSend: @Sendable () throws -> Void) async throws
}
