import Foundation

/// A thread's context usage as its card reports it (`ThreadCard.contextUsage`).
struct ThreadCardUsage: Sendable, Equatable {
    let usedTokens: Int
    let costAmount: Double?
    let costCurrency: String?

    init(usedTokens: Int, costAmount: Double? = nil, costCurrency: String? = nil) {
        self.usedTokens = usedTokens
        self.costAmount = costAmount
        self.costCurrency = costCurrency
    }

    init?(card: [String: Any]) {
        guard let usage = card["contextUsage"] as? [String: Any],
              let used = (usage["usedTokens"] as? NSNumber)?.intValue, used >= 0 else { return nil }
        let cost = usage["cost"] as? [String: Any]
        let amount = (cost?["amount"] as? NSNumber)?.doubleValue
        self.init(usedTokens: used, costAmount: amount.flatMap { $0.isFinite ? $0 : nil }, costCurrency: cost?["currency"] as? String)
    }
}

/// Threads the person marked unread on this phone. A host has no command for it (`mark_read` only moves the read mark
/// forward), so Web and Android keep the same list on the device. Opening the thread or marking it read removes the mark.
final class ThreadManualUnreadMarks: @unchecked Sendable {
    static let storageKey = "goat.mobile.threads.manualUnread"
    static let maxMarks = 500
    static let shared = ThreadManualUnreadMarks(defaults: .standard)

    private let lock = NSLock()
    private let defaults: UserDefaults
    private var markedAt: [String: Double]

    init(defaults: UserDefaults) {
        self.defaults = defaults
        markedAt = (defaults.dictionary(forKey: Self.storageKey) as? [String: Double]) ?? [:]
    }

    var threadIDs: Set<String> { lock.withLock { Set(markedAt.keys) } }

    func mark(_ threadID: String, at date: Date = Date()) {
        lock.withLock {
            markedAt[threadID] = date.timeIntervalSince1970
            if markedAt.count > Self.maxMarks, let oldest = markedAt.min(by: { $0.value < $1.value })?.key {
                markedAt.removeValue(forKey: oldest)
            }
            defaults.set(markedAt, forKey: Self.storageKey)
        }
    }

    /// True when one of the threads was marked.
    @discardableResult
    func clear(_ threadIDs: [String]) -> Bool {
        lock.withLock {
            var changed = false
            for id in threadIDs where markedAt.removeValue(forKey: id) != nil { changed = true }
            if changed { defaults.set(markedAt, forKey: Self.storageKey) }
            return changed
        }
    }
}

/// What the thread list reads from host answers that no other screen keeps.
final class LiveThreadListFacts: @unchecked Sendable {
    private let lock = NSLock()
    private var matchesByQuery: [String: [String: String]] = [:]
    private var repositoryRootsByEnv: [String: [String: String]] = [:]
    private var programsByEnv: [String: [String: TerminalProgramState]] = [:]
    private var unreadMarks = ThreadManualUnreadMarks.shared
    private var worktreesFromRemoteByEnv: [String: Bool] = [:]
    private var mismatchByEnv: [String: HostProtocolMismatch] = [:]
    /// The questions of each computer that may be closed without an answer. A computer is a key once its inbox arrived.
    private var dismissibleByEnv: [String: Set<String>] = [:]
    private var remoteForkEnvs: Set<String> = []
    private var projectDefaultsByEnv: [String: [String: NewTaskProjectDefault]] = [:]

    var manualUnread: ThreadManualUnreadMarks {
        get { lock.withLock { unreadMarks } }
        set { lock.withLock { unreadMarks = newValue } }
    }

    /// `terminalNodeID` is the machine a `terminal_status` came from when the host relays it.
    func record(frameType: String, root: [String: Any], environmentID: String, terminalNodeID: String?) {
        switch frameType {
        case "projects": recordProjects(root, environmentID: environmentID)
        case "phone_hello": lock.withLock { mismatchByEnv[environmentID] = HostProtocolMismatch(phoneHello: root) }
        case "host_status": lock.withLock {
            if root["remoteSideChatFork"] as? Bool == true { remoteForkEnvs.insert(environmentID) } else { remoteForkEnvs.remove(environmentID) }
        }
        case "settings": recordSettings(root, environmentID: environmentID)
        case "terminal_status": recordTerminalStatus(root, environmentID: environmentID, nodeID: terminalNodeID)
        default: break
        }
    }

    func forget(environmentID: String) {
        lock.withLock {
            repositoryRootsByEnv.removeValue(forKey: environmentID)
            programsByEnv.removeValue(forKey: environmentID)
            worktreesFromRemoteByEnv.removeValue(forKey: environmentID)
            projectDefaultsByEnv.removeValue(forKey: environmentID)
            mismatchByEnv.removeValue(forKey: environmentID)
            dismissibleByEnv.removeValue(forKey: environmentID)
            remoteForkEnvs.remove(environmentID)
        }
    }

    // MARK: Project repository roots

    private func recordProjects(_ root: [String: Any], environmentID: String) {
        guard let projects = root["projects"] as? [[String: Any]] else { return }
        var roots: [String: String] = [:]
        for project in projects {
            guard let id = Self.text(project["id"]),
                  let path = Self.text((project["repositoryIdentity"] as? [String: Any])?["rootPath"]) else { continue }
            roots["\(environmentID):\(id)"] = path
        }
        lock.withLock { repositoryRootsByEnv[environmentID] = roots }
        recordProjectDefaults(projects, environmentID: environmentID)
    }

    // MARK: New Task defaults

    /// Also called with the projects of a machine that is reached through another one.
    func recordProjectDefaults(_ projects: [[String: Any]], environmentID: String) {
        var defaults: [String: NewTaskProjectDefault] = [:]
        for project in projects {
            guard let id = Self.text(project["id"]) else { continue }
            defaults[id] = NewTaskProjectDefault(wire: project["defaultModelSelection"] as? [String: Any])
        }
        lock.withLock { projectDefaultsByEnv[environmentID] = defaults }
    }

    func projectDefault(environmentID: String, projectID: String) -> NewTaskProjectDefault? {
        lock.withLock { projectDefaultsByEnv[environmentID]?[projectID] }
    }

    /// A relayed settings frame names the machine it is about.
    private func recordSettings(_ root: [String: Any], environmentID: String) {
        guard let value = (root["settings"] as? [String: Any])?["newWorktreesStartFromOrigin"] as? Bool else { return }
        let owner = Self.text((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
        lock.withLock { worktreesFromRemoteByEnv[owner] = value }
    }

    func startsNewWorktreesFromRemote(environmentID: String) -> Bool? { lock.withLock { worktreesFromRemoteByEnv[environmentID] } }

    /// Each project's repository root on its machine, by `"<envID>:<projectID>"`.
    func repositoryRoots() -> [String: String] {
        lock.withLock { repositoryRootsByEnv.values.reduce(into: [:]) { $0.merge($1) { first, _ in first } } }
    }

    // MARK: Terminal programs

    /// A status without `programState` clears the last report (`host_frame_vcs_runtime.rs:184-185`).
    private func recordTerminalStatus(_ root: [String: Any], environmentID: String, nodeID: String?) {
        guard let id = Self.text(root["terminalId"]) ?? Self.text(root["id"]) else { return }
        let state = (root["programState"] as? [String: Any]).flatMap(TerminalProgramState.init(wire:))
        lock.withLock { programsByEnv[environmentID, default: [:]][Self.terminalKey(id, nodeID: nodeID)] = state }
    }

    func programState(of session: TerminalSessionItem) -> TerminalProgramState? {
        let scope = LiveTerminalSessionID.decode(session.sessionID)
        let key = Self.terminalKey(scope?.rawTerminalID ?? session.sessionID, nodeID: scope?.remoteNodeID)
        return lock.withLock { programsByEnv[scope?.environmentID ?? session.environmentID]?[key] }
    }

    private static func terminalKey(_ id: String, nodeID: String?) -> String { "\(nodeID ?? "")::\(id)" }

    // MARK: Hosts and Inbox

    func protocolMismatch(environmentID: String) -> HostProtocolMismatch? { lock.withLock { mismatchByEnv[environmentID] } }

    /// The computer creates forks of threads on machines behind it.
    func forksRemoteThreads(environmentID: String) -> Bool { lock.withLock { remoteForkEnvs.contains(environmentID) } }

    /// Web's rule (inbox/feed.ts): every question that can be answered, except a resend hold, for which the host refuses cancel.
    static func canDismiss(_ item: InboxDecisionItem, wire: [String: Any]) -> Bool {
        item.canOperate && item.kind == .userInput && (wire["kind"] as? String)?.lowercased() != "resend"
            && (wire["pending"] as? [String: Any])?["dismissible"] as? Bool != false
    }

    /// Called with each complete inbox. A reconnect keeps the last one.
    func recordInbox(dismissible: Set<String>, environmentID: String) { lock.withLock { dismissibleByEnv[environmentID] = dismissible } }
    func hasInbox(environmentID: String) -> Bool { lock.withLock { dismissibleByEnv[environmentID] != nil } }
    func isDismissible(inboxItemID: String) -> Bool { lock.withLock { dismissibleByEnv.values.contains { $0.contains(inboxItemID) } } }

    // MARK: Search matches

    /// The message a thread was found by, for the query it was found with.
    func recordSearchMatch(threadID: String, messageID: String?, query: String) {
        guard let messageID else { return }
        lock.withLock {
            if matchesByQuery[query] == nil, matchesByQuery.count >= 16 { matchesByQuery.removeAll() }
            matchesByQuery[query, default: [:]][threadID] = messageID
        }
    }

    func searchMatch(threadID: String, query: String) -> String? { lock.withLock { matchesByQuery[query]?[threadID] } }

    private static func text(_ raw: Any?) -> String? {
        guard let value = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }
}
