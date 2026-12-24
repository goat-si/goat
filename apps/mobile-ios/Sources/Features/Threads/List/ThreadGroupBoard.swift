import Foundation

/// Finds the thread a group member names.
struct ThreadGroupCardIndex {
    private var byMachineAndRaw: [String: [String: ThreadSummary]] = [:]
    private var byRaw: [String: ThreadSummary] = [:]
    private var ambiguousRawIDs = Set<String>()

    init(threads: [ThreadSummary]) {
        for thread in threads where !thread.isArchived {
            let raw = HostScopedThreadID.rawThreadID(from: thread.id)
            byMachineAndRaw[thread.machineID, default: [:]][raw] = thread
            if byRaw[raw] == nil {
                byRaw[raw] = thread
            } else if byRaw[raw]?.id != thread.id {
                ambiguousRawIDs.insert(raw)
            }
        }
    }

    func thread(for member: ThreadGroupMemberRecord, in group: ThreadGroupRecord) -> ThreadSummary? {
        byMachineAndRaw[member.machineID]?[member.threadID]
            ?? byMachineAndRaw[group.environmentID]?[member.threadID]
            // A member names its machine by node ID, and the phone lists a machine it is paired with under its own
            // environment ID, so a thread ID only one machine has is that member.
            ?? (member.machineID == "local" || !ambiguousRawIDs.contains(member.threadID) ? byRaw[member.threadID] : nil)
    }
}

/// One thread group across its machines: each member's state, tokens and cost, and what they add up to
/// (Web `OrchestrationBoard.tsx`, `threadGroups.ts` `resolveThreadGroup`).
struct ThreadGroupBoard: Equatable {
    enum Status: Equatable {
        case running, queued, needsYou, failed, idle, unknown

        init(_ status: ThreadListStatus?) {
            switch status {
            case .working?: self = .running
            case .waiting?: self = .queued
            // A usage limit is a needs-you request on the card.
            case .approval?, .input?, .request?, .limited?: self = .needsYou
            case .failed?: self = .failed
            case .ready?: self = .idle
            case nil: self = .unknown
            }
        }

        func label(_ locale: Locale) -> String {
            switch self {
            case .running: ThreadOrganizeCopy.text("Running", "실행 중", locale)
            case .queued: ThreadOrganizeCopy.text("Queued", "대기 중", locale)
            case .needsYou: ThreadOrganizeCopy.text("Needs you", "확인 필요", locale)
            case .failed: ThreadOrganizeCopy.text("Failed", "실패", locale)
            case .idle: ThreadOrganizeCopy.text("Idle", "유휴", locale)
            case .unknown: ThreadOrganizeCopy.text("Unreachable", "연결할 수 없음", locale)
            }
        }
    }

    struct Member: Identifiable, Equatable {
        let record: ThreadGroupMemberRecord
        /// Nil when the phone does not have the thread's card.
        let thread: ThreadSummary?
        let usage: ThreadCardUsage?
        /// The thread runs on a machine another computer relays.
        let isRelayed: Bool
        let hasActiveRun: Bool

        var id: String { record.id }
        var status: Status { Status(thread?.status) }
        /// Web `stoppable`: a run that waits for the person can be stopped too.
        var canStop: Bool { status == .running || status == .queued || hasActiveRun }
    }

    struct Machine: Identifiable, Equatable {
        let id: String
        let name: String
        var members: [Member]
    }

    private(set) var machines: [Machine] = []

    init(group: ThreadGroupRecord, threads: [ThreadSummary], usage: (ThreadSummary) -> ThreadCardUsage?,
         isRelayed: (ThreadSummary) -> Bool, hasActiveRun: (ThreadSummary) -> Bool) {
        let cards = ThreadGroupCardIndex(threads: threads)
        for record in group.members {
            let thread = cards.thread(for: record, in: group)
            let member = Member(record: record, thread: thread, usage: thread.flatMap(usage), isRelayed: thread.map(isRelayed) ?? false,
                                hasActiveRun: thread.map(hasActiveRun) ?? false)
            let machineID = thread?.machineID ?? record.machineID
            if let index = machines.firstIndex(where: { $0.id == machineID }) {
                machines[index].members.append(member)
            } else {
                machines.append(Machine(id: machineID, name: thread?.machineName ?? record.machineID, members: [member]))
            }
        }
    }

    var members: [Member] { machines.flatMap(\.members) }
    func count(_ status: Status) -> Int { members.filter { $0.status == status }.count }
    var usedTokens: Int { members.reduce(0) { $0 + ($1.usage?.usedTokens ?? 0) } }

    /// Cost per currency, as each engine reports it.
    var costs: [String: Double] {
        members.reduce(into: [:]) { sums, member in
            if let usage = member.usage, let amount = usage.costAmount { sums[usage.costCurrency ?? "USD", default: 0] += amount }
        }
    }

    func summary(_ locale: Locale) -> String {
        var parts = [Status.running, .needsYou, .idle].map { "\($0.label(locale)) \(count($0))" }
        if members.contains(where: { $0.usage != nil }) { parts.append(Self.tokens(usedTokens, locale)) }
        parts += costs.sorted { $0.key < $1.key }.map { Self.cost($0.value, currency: $0.key, locale) }
        return parts.joined(separator: " · ")
    }

    static func tokens(_ count: Int, _ locale: Locale) -> String {
        let number = count.formatted(.number.locale(locale))
        return ThreadOrganizeCopy.text("\(number) tokens", "토큰 \(number)", locale)
    }

    static func cost(_ amount: Double, currency: String, _ locale: Locale) -> String {
        amount.formatted(.currency(code: currency).locale(locale))
    }
}
