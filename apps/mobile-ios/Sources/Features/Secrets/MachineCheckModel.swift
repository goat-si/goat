import Foundation
import Observation

/// The screen of one check with six digits. The host's digits are never typed here: the person compares two screens.
@MainActor
@Observable
final class MachineCheckModel {
    enum Phase: Equatable {
        case starting
        case comparing(code: String, expiresAtMs: Int64)
        case checked
        /// The person said that the digits differ. Nothing is stored.
        case different
        case problem(MachineCheckProblem)
    }

    private(set) var phase = Phase.starting
    private(set) var machine: String
    @ObservationIgnored private let start: () async throws -> MachineCheckSession
    @ObservationIgnored private let nowMs: () -> Int64
    @ObservationIgnored private var session: MachineCheckSession?
    @ObservationIgnored private var attempt = 0

    init(machine: String, start: @escaping () async throws -> MachineCheckSession,
         nowMs: @escaping () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }) {
        self.machine = machine
        self.start = start
        self.nowMs = nowMs
    }

    func begin() async {
        await finish()
        attempt += 1
        let current = attempt
        phase = .starting
        do {
            let next = try await start()
            guard attempt == current else { return await next.end() }
            session = next
            machine = next.machine
            phase = .comparing(code: next.code, expiresAtMs: next.expiresAtMs)
        } catch {
            guard attempt == current else { return }
            phase = .problem((error as? MachineCheckProblem) ?? .failed)
        }
    }

    /// Seconds left for the comparison. At zero the digits go away, and a new check is needed.
    func secondsLeft() -> Int {
        guard case .comparing(_, let expiresAtMs) = phase else { return 0 }
        return max(0, Int((expiresAtMs - nowMs() + 999) / 1000))
    }

    func expireIfDue() async {
        guard case .comparing = phase, secondsLeft() == 0 else { return }
        phase = .problem(.expired)
        await finish()
    }

    func matches() async {
        guard case .comparing = phase, let session else { return }
        do {
            guard secondsLeft() > 0 else { throw MachineCheckProblem.expired }
            try session.confirm()
            phase = .checked
        } catch {
            phase = .problem((error as? MachineCheckProblem) ?? .failed)
        }
        await finish()
    }

    func differs() async {
        guard case .comparing = phase else { return }
        phase = .different
        await finish()
    }

    /// The sheet is gone. The digits leave the machine's screen too.
    func close() async {
        attempt += 1
        await finish()
    }

    private func finish() async {
        guard let session else { return }
        self.session = nil
        await session.end()
    }
}
