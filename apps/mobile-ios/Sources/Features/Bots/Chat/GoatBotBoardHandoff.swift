import Foundation
import Observation

/// What the handoff sheet shows of a bot's board, beside one of its work threads (RN MobileBoardHandoff.tsx).
public struct GoatBotBoardPeek: Sendable, Equatable {
    public struct Item: Sendable, Equatable, Identifiable {
        public let id: String
        public let text: String
    }

    public struct Member: Sendable, Equatable, Identifiable {
        public let id: String
        /// Raw id on the board's computer.
        public let threadID: String
        public let alias: String?
    }

    /// False until the bot has a board. Reading never creates one.
    public var exists = false
    public var isReadOnly = false
    public var goalTitle: String?
    public var goalLine: String?
    public var outcomes: [Item] = []
    /// Active members only.
    public var members: [Member] = []
    public var canOperate = false
    /// The host joins only threads of the board's own computer.
    public var isOnBoardComputer = false
    public var isMember = false

    public var canJoin: Bool { exists && !isReadOnly && canOperate && isOnBoardComputer && !isMember }
}

public protocol GoatBotBoardClientProtocol: Sendable {
    /// The board of the bot's own conversation, seen from one work thread.
    func goatBotBoardPeek(botID: String, workThreadID: String) async throws -> GoatBotBoardPeek
    /// The person puts the work thread on that board (`board_action` `join_thread`).
    func goatBotJoinBoard(botID: String, workThreadID: String) async throws
}

extension LiveGoatCoreClient: GoatBotBoardClientProtocol {
    public func goatBotBoardPeek(botID: String, workThreadID: String) async throws -> GoatBotBoardPeek {
        let target = try confirmedBotTarget(botID)
        let boardID = try Self.boardID(target)
        var peek = GoatBotBoardPeek()
        let connected = lock.withLock { socketIDByEnv[target.transportEnvironmentID] != nil }
        peek.canOperate = frames.botSettings.snapshot(for: target.transportEnvironmentID).canOperate(connected: connected)
        let work = try? resolveDevSurfaceThreadRoute(scopedOrRawThreadID: workThreadID)
        peek.isOnBoardComputer = work?.logicalEnvID == target.botEnvironmentID

        // The summary says whether there is a board at all; the other two refuse without one.
        let environmentID = target.transportEnvironmentID
        let summary = try Self.boardAnswer(
            await boardAction(environmentID, Self.boardParams(target, ["action": "summary", "boardId": boardID]))
        )["summary"] as? [String: Any]
        guard let summary else { return peek }
        peek.exists = true
        peek.isReadOnly = (summary["readOnly"] as? Bool) == true || (summary["tombstoned"] as? Bool) == true
        let planParams = Self.boardParams(target, ["action": "plan_read", "input": ["boardId": boardID]])
        let memberParams = Self.boardParams(target, ["action": "members", "input": ["boardId": boardID]])
        async let planRaw = boardAction(environmentID, planParams)
        async let memberRaw = boardAction(environmentID, memberParams)
        let (planJSON, memberJSON) = try await (planRaw, memberRaw)
        let text = LiveGoatCoreClientBotSettingsStore.nonEmpty
        guard let plan = (try Self.boardAnswer(planJSON)["result"] as? [String: Any])?["plan"] as? [String: Any],
              let members = (try Self.boardAnswer(memberJSON)["result"] as? [String: Any])?["members"] as? [[String: Any]] else {
            throw GoatCoreError.rpcFailure(message: "Invalid board response.")
        }
        let goal = plan["goal"] as? [String: Any]
        peek.goalTitle = text(goal?["title"])
        peek.goalLine = text(goal?["line"])
        peek.outcomes = ((plan["outcomes"] as? [[String: Any]]) ?? []).compactMap { outcome in
            guard let id = text(outcome["id"]), let words = text(outcome["text"]) else { return nil }
            return .init(id: id, text: words)
        }
        peek.members = members.compactMap { member in
            guard member["active"] as? Bool == true, let id = text(member["memberId"]), let thread = text(member["threadKey"]) else { return nil }
            return .init(id: id, threadID: thread, alias: text(member["alias"]))
        }
        peek.isMember = peek.isOnBoardComputer && peek.members.contains { $0.threadID == work?.rawThreadID }
        return peek
    }

    public func goatBotJoinBoard(botID: String, workThreadID: String) async throws {
        let target = try confirmedBotTarget(botID)
        _ = try requireOperableBotSettingsEnvironment(target.transportEnvironmentID, message: "Permission required to join a board.")
        let work = try resolveDevSurfaceThreadRoute(scopedOrRawThreadID: workThreadID)
        guard work.logicalEnvID == target.botEnvironmentID else {
            throw GoatCoreError.rpcFailure(message: "This thread runs on another computer than the board.")
        }
        let action = ["action": "join_thread", "boardId": try Self.boardID(target), "threadId": work.rawThreadID]
        _ = try await boardAction(target.transportEnvironmentID, Self.boardParams(target, action))
    }

    /// A bot's board belongs to its own conversation, whichever chat tab is open.
    private static func boardID(_ target: ConfirmedBotTarget) throws -> String {
        let owner = HostScopedThreadID.rawThreadID(from: target.sessionThreadID)
        guard !owner.isEmpty else { throw GoatCoreError.rpcFailure(message: "This bot has no conversation yet.") }
        return "brd_\(owner)"
    }

    private static func boardParams(_ target: ConfirmedBotTarget, _ action: [String: Any]) -> String {
        var params: [String: Any] = ["action": action]
        if let machine = target.remoteMachine?.wireObject { params["machine"] = machine }
        return LiveGoatCoreClientProjections.encodeJSON(params)
    }

    private func boardAction(_ environmentID: String, _ paramsJSON: String) async throws -> String? {
        try await performCanonicalRPC(
            environmentID: environmentID, method: "board_action", paramsJSON: paramsJSON, clientRequestID: UUID().uuidString
        )
    }

    private static func boardAnswer(_ raw: String?) throws -> [String: Any] {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            throw GoatCoreError.rpcFailure(message: "Invalid board response.")
        }
        return (root["boardAction"] as? [String: Any]) ?? root
    }
}

protocol MobileBotBoardForwarding: GoatCoreClientProtocol, GoatBotBoardClientProtocol {}
extension CutoverGatedGoatCoreClient: MobileBotBoardForwarding {}
extension DeferredLiveGoatCoreClient: MobileBotBoardForwarding {}

extension MobileBotBoardForwarding {
    public func goatBotBoardPeek(botID: String, workThreadID: String) async throws -> GoatBotBoardPeek {
        try await mobileLiveClient(self).goatBotBoardPeek(botID: botID, workThreadID: workThreadID)
    }

    public func goatBotJoinBoard(botID: String, workThreadID: String) async throws {
        try await mobileLiveClient(self).goatBotJoinBoard(botID: botID, workThreadID: workThreadID)
    }
}

extension GoatBotFullViewModel {
    /// Only where the host says it has boards (RN useMobileBoard.ts:362), and never on a preview client.
    var offersBoard: Bool { parity.live.offersBoard && liveVoiceClient is any GoatBotBoardClientProtocol }

    func boardHandoff(for thread: ThreadSummary, scopedID: String) -> GoatBotBoardHandoffModel? {
        guard offersBoard, let client = liveVoiceClient as? any GoatBotBoardClientProtocol, let bot else { return nil }
        let titles = homeWorkItems.flatMap { [$0.thread] + $0.childThreads }.map { ($0.id, $0.title) } + bot.chats.map { ($0.id, bot.name) }
        return GoatBotBoardHandoffModel(
            client: client, botID: canonicalServiceBotID(for: bot), botName: bot.name, workThreadID: scopedID, workTitle: thread.title,
            titles: Dictionary(titles.map { (HostScopedThreadID.rawThreadID(from: $0.0), $0.1) }, uniquingKeysWith: { first, _ in first })
        )
    }
}

@Observable
@MainActor
final class GoatBotBoardHandoffModel: Identifiable {
    let botName: String
    let workThreadID: String
    let workTitle: String
    private let client: any GoatBotBoardClientProtocol
    private let botID: String
    private let titles: [String: String]

    private(set) var peek: GoatBotBoardPeek?
    private(set) var loadError: String?
    private(set) var joinError: String?
    private(set) var isJoining = false

    init(
        client: any GoatBotBoardClientProtocol, botID: String, botName: String, workThreadID: String, workTitle: String,
        titles: [String: String] = [:]
    ) {
        self.client = client
        self.botID = botID
        self.botName = botName
        self.workThreadID = workThreadID
        self.workTitle = workTitle
        self.titles = titles
    }

    func load() async {
        loadError = nil
        do {
            peek = try await client.goatBotBoardPeek(botID: botID, workThreadID: workThreadID)
        } catch {
            // A board that was read stays on screen.
            if peek == nil { loadError = GoatBotFullViewModel.parityMessage(error) }
        }
    }

    func join() async {
        guard peek?.canJoin == true, !isJoining else { return }
        isJoining = true
        joinError = nil
        do {
            try await client.goatBotJoinBoard(botID: botID, workThreadID: workThreadID)
            // Joined, even if the next read fails: the button must not offer it again.
            peek?.isMember = true
            await load()
        } catch {
            joinError = GoatBotFullViewModel.parityMessage(error)
        }
        isJoining = false
    }

    /// A member's thread title, then its board name, then a short id.
    func name(_ member: GoatBotBoardPeek.Member) -> String {
        titles[member.threadID] ?? member.alias ?? String(member.id.prefix(12))
    }
}
