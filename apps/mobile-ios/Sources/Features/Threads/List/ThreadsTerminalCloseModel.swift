import Foundation
import Observation

/// Closes terminals from the Threads tab's list: asks where something still runs, takes the row and the count away at once, and puts
/// back what the computer refused.
@Observable
@MainActor
public final class ThreadsTerminalCloseModel {
    /// The question on screen. One terminal, or every ended one.
    public struct Question: Identifiable, Equatable {
        public let id = UUID()
        public let sessions: [TerminalSessionItem]
        public let title: String
        public let message: String
    }

    public struct Failure: Identifiable, Equatable {
        public let id = UUID()
        public let title: String
        public let message: String
        /// Offered again by the alert. Empty where another try cannot help.
        public let sessions: [TerminalSessionItem]
    }

    public internal(set) var question: Question?
    public internal(set) var failure: Failure?
    /// Rows on their way out.
    private var closing: Set<String> = []
    /// Computers that do not let this phone run terminals.
    private var refusedEnvironments: Set<String> = []

    /// The terminals as the list has them now, and what to do once some are gone.
    @ObservationIgnored var current: () -> [TerminalSessionItem] = { [] }
    @ObservationIgnored var closed: (TerminalSessionItem) -> Void = { _ in }

    public init() {}

    static func key(_ session: TerminalSessionItem) -> String {
        "\(session.environmentID)::\(HostScopedThreadID.rawThreadID(from: session.threadID))::\(session.sessionID)"
    }

    func isClosing(_ session: TerminalSessionItem) -> Bool { closing.contains(Self.key(session)) }

    public func canClose(_ session: TerminalSessionItem) -> Bool { !refusedEnvironments.contains(session.environmentID) }

    /// Reads the permission of each computer in the list. One that does not answer keeps its rows as they are.
    public func loadAccess(environmentIDs: Set<String>, client: any GoatCoreClientProtocol) async {
        for id in environmentIDs.sorted() {
            guard let access = try? await client.terminalAccess(environmentID: id) else { continue }
            note(access, environmentID: id)
        }
    }

    private func note(_ access: TerminalAccess, environmentID: String) {
        if access.canOperate { refusedEnvironments.remove(environmentID) } else { refusedEnvironments.insert(environmentID) }
    }

    /// The close button, the swipe and the long press of a row.
    public func requestClose(_ session: TerminalSessionItem, name: String, machineName: String?, client: any GoatCoreClientProtocol) async {
        guard !isClosing(session) else { return }
        guard canClose(session) else { return refuse(machineName: machineName) }
        if latest(session).asksBeforeClose { return ask(session, name: name) }
        await close([session], confirmed: false, names: [Self.key(session): name], machineName: machineName, client: client)
    }

    /// Close all ended terminals. `sessions` are the ones the machine filter shows.
    public func requestCloseEnded(_ sessions: [TerminalSessionItem], machineNames: [String: String]) {
        let ended = sessions.filter { !$0.asksBeforeClose && canClose($0) && !isClosing($0) }
        guard !ended.isEmpty else { return }
        let machines = Set(ended.map(\.environmentID)).map { machineNames[$0] ?? $0 }.sorted()
        question = Question(
            sessions: ended,
            title: String(format: TerminalL10n.string(.closeEndedTitle), Int64(ended.count)),
            message: machines.count > 1
                ? String(format: TerminalL10n.string(.closeEndedOnMachines), machines.joined(separator: ", "))
                : TerminalL10n.string(.closeEndedMessage)
        )
    }

    public func confirm(_ asked: Question, client: any GoatCoreClientProtocol) async {
        question = nil
        await close(asked.sessions, confirmed: asked.sessions.contains(where: \.asksBeforeClose), names: [:], machineName: nil, client: client)
    }

    public func retry(_ failed: Failure, client: any GoatCoreClientProtocol) async {
        failure = nil
        await close(failed.sessions, confirmed: failed.sessions.contains(where: \.asksBeforeClose), names: [:], machineName: nil, client: client)
    }

    private func close(
        _ sessions: [TerminalSessionItem], confirmed: Bool, names: [String: String], machineName: String?,
        client: any GoatCoreClientProtocol
    ) async {
        let targets = sessions.filter { !isClosing($0) }
        guard !targets.isEmpty else { return }
        closing.formUnion(targets.map(Self.key))
        var failed: [TerminalSessionItem] = []
        var reason = ""
        for session in targets {
            let key = Self.key(session)
            defer { closing.remove(key) }
            do {
                let access = try await client.terminalAccess(environmentID: session.environmentID)
                note(access, environmentID: session.environmentID)
                guard access.canOperate else {
                    if targets.count == 1 { return refuse(machineName: machineName) }
                    failed.append(session)
                    continue
                }
                // It can have started again since the row was drawn. A question about one terminal can be asked again; a sweep
                // leaves it open.
                if !confirmed, latest(session).asksBeforeClose {
                    if targets.count == 1 { return ask(latest(session), name: names[key] ?? session.metadata.title) }
                    continue
                }
                _ = try await client.closeTerminalSession(sessionID: session.sessionID)
                closed(session)
            } catch {
                failed.append(session)
                reason = GoatCoreError.userFacingMessage(for: error, fallback: TerminalL10n.string(.closeFailedMessage))
            }
        }
        guard !failed.isEmpty else { return }
        failure = Failure(
            title: targets.count == 1 ? TerminalL10n.string(.closeFailedTitle)
                : String(format: TerminalL10n.string(.closeEndedFailed), Int64(failed.count)),
            message: reason.isEmpty ? TerminalL10n.string(.closeFailedMessage) : reason,
            sessions: failed
        )
    }

    private func latest(_ session: TerminalSessionItem) -> TerminalSessionItem {
        current().first { Self.key($0) == Self.key(session) } ?? session
    }

    private func ask(_ session: TerminalSessionItem, name: String) {
        let copy = terminalCloseCopy(labels: [name])
        question = Question(sessions: [session], title: copy.title, message: copy.message)
    }

    private func refuse(machineName: String?) {
        failure = Failure(
            title: TerminalL10n.string(.closeFailedTitle),
            message: String(format: TerminalL10n.string(.closeNotAllowed), machineName ?? TerminalL10n.string(.machine)),
            sessions: []
        )
    }
}

extension ThreadsViewModel {
    /// Ties the close model to the list it works on.
    func connectTerminalCloses() {
        terminalCloses.current = { [weak self] in self?.terminalSessions ?? [] }
        terminalCloses.closed = { [weak self] session in self?.terminalWasClosed(session) }
    }

    /// The signal carries the terminal when its own screen closed it.
    func noteTerminalsChanged(_ signal: Notification) {
        if let session = signal.object as? TerminalSessionItem { terminalWasClosed(session) } else { noteTerminalsChanged() }
    }

    /// Drops the row for good. An answer still on its way was asked for before the close, so it no longer counts.
    private func terminalWasClosed(_ session: TerminalSessionItem) {
        let key = ThreadsTerminalCloseModel.key(session)
        terminalSessions.removeAll { ThreadsTerminalCloseModel.key($0) == key }
        terminalGeneration &+= 1
        noteTerminalsChanged()
    }
}
