import Foundation

public extension Notification.Name {
    /// An approval given while its machine was offline could not be delivered.
    static let goatOfflineApprovalRefused = Notification.Name("si.goat.native.offlineApprovalRefused")
}

/// An answer to an approval or a question, given while the machine was offline, that the machine did not take.
public struct RefusedOfflineApproval: Codable, Sendable, Equatable, Identifiable {
    /// The outbox entry.
    public let id: String
    /// The paired machine that carries the thread.
    public let environmentID: String
    /// The machine the thread runs on: the paired machine itself, or one behind it.
    public let machineID: String
    /// The thread as the app opens it.
    public let threadID: String
    public let reason: String?
    /// The connection was lost each time before the machine answered, so it may have taken the answer after all.
    public let mayHaveArrived: Bool

    public init(id: String, environmentID: String, machineID: String, threadID: String, reason: String?, mayHaveArrived: Bool = false) {
        self.id = id
        self.environmentID = environmentID
        self.machineID = machineID
        self.threadID = threadID
        self.reason = reason
        self.mayHaveArrived = mayHaveArrived
    }

    init(_ record: NativeOutboxEntryRecord, reason: String?) {
        let machine = LiveGoatCoreClientProjections.parseJSONObject(record.payloadJSON)?["machine"] as? [String: Any]
        let node = (machine?["nodeId"] as? String)?.trimmedNonEmpty
        self.init(
            id: record.entryID, environmentID: record.environmentID, machineID: node ?? record.environmentID,
            threadID: HostScopedThreadID.format(
                environmentID: record.environmentID,
                threadID: node.map { "goat2-remote:\($0):\(record.scopeID)" } ?? record.scopeID
            ),
            reason: record.waitReason == .deliveryUncertain ? nil : reason,
            mayHaveArrived: record.waitReason == .deliveryUncertain
        )
    }

    public var threadRef: GoatThreadRef { GoatThreadRef(environmentId: environmentID, threadId: threadID) }

    public func title(korean: Bool) -> String {
        if mayHaveArrived { return korean ? "답변이 전달됐는지 확인할 수 없습니다" : "Your answer may not have arrived" }
        return korean ? "답변이 전달되지 않았습니다" : "Your answer was not delivered"
    }

    public func message(korean: Bool) -> String {
        let machine = GoatMachineNameDirectory.shared.name(for: machineID)
        let lead: String
        if mayHaveArrived {
            lead = korean
                ? "\(machine.map { "\($0) 기기와" } ?? "기기와")의 연결이 계속 끊겨 승인 답변을 확인하지 못했습니다. 스레드를 확인해 주세요."
                : "The connection to \(machine ?? "the machine") kept dropping before it confirmed your answer. Check the thread."
        } else {
            lead = korean
                ? "오프라인일 때 보낸 승인 답변을 \(machine.map { "\($0) 기기가" } ?? "기기가") 받지 않았습니다."
                : "\(machine ?? "The machine") did not take the answer you gave while it was offline."
        }
        let next = korean ? "이 스레드에서 기다리던 메시지는 이어서 전송됩니다." : "Messages waiting in this thread are sent next."
        let detail = reason?.trimmedNonEmpty.map { ".!?。".contains($0.last ?? ".") ? $0 : $0 + "." }
        return [lead, detail, next].compactMap { $0 }.joined(separator: " ")
    }
}

/// Keeps refused answers until the person has seen them, also over a restart: the outbox drains in the background too.
public final class RefusedOfflineApprovalStore: @unchecked Sendable {
    public static let shared = RefusedOfflineApprovalStore(defaults: .standard)
    static let limit = 8
    private static let key = "goat.refusedOfflineApprovals.v1"

    private let defaults: UserDefaults
    private let lock = NSLock()

    public init(defaults: UserDefaults) { self.defaults = defaults }

    /// Oldest first.
    public var pending: [RefusedOfflineApproval] { lock.withLock { read() } }

    public func record(_ approval: RefusedOfflineApproval) {
        lock.withLock { write(read().filter { $0.id != approval.id } + [approval]) }
        NotificationCenter.default.post(name: .goatOfflineApprovalRefused, object: self)
    }

    public func acknowledge(_ id: String) { lock.withLock { write(read().filter { $0.id != id }) } }
    public func forget(environmentID: String) { lock.withLock { write(read().filter { $0.environmentID != environmentID }) } }

    private func read() -> [RefusedOfflineApproval] {
        guard let data = defaults.data(forKey: Self.key) else { return [] }
        do { return try JSONDecoder().decode([RefusedOfflineApproval].self, from: data) }
        catch { GoatCoreLog.warning("Refused approvals could not be read: \(error)"); return [] }
    }

    private func write(_ approvals: [RefusedOfflineApproval]) {
        guard !approvals.isEmpty else { return defaults.removeObject(forKey: Self.key) }
        do { defaults.set(try JSONEncoder().encode(Array(approvals.suffix(Self.limit))), forKey: Self.key) }
        catch { GoatCoreLog.warning("Refused approvals could not be saved: \(error)") }
    }
}
