import Foundation

/// RN `useRelayedThreadMachineInterest.ts`: an open thread that runs on a relayed machine keeps that machine linked
/// (`open_machine`, `set_machine_interest: visible`) on the relaying host, because a host drops a machine's frames at
/// summary. Holds are counted per machine, so the last screen to close returns it to summary.
final class ThreadMachineInterestHolds: @unchecked Sendable {
    struct Machine: Equatable {
        let hostEnvironmentID: String
        let nodeID: String
        let name: String

        func isSame(as other: Machine) -> Bool {
            hostEnvironmentID == other.hostEnvironmentID && nodeID == other.nodeID
        }
    }

    /// Held across each send, so a release never overtakes the raise before it.
    private let lock = NSLock()
    private var holds: [UUID: Machine] = [:]

    func add(_ machine: Machine, raise: (Machine) -> Void) -> UUID {
        lock.withLock {
            let isFirst = !holds.values.contains { $0.isSame(as: machine) }
            let token = UUID()
            holds[token] = machine
            if isFirst { raise(machine) }
            return token
        }
    }

    func remove(_ token: UUID, lower: (Machine) -> Void) {
        lock.withLock {
            guard let machine = holds.removeValue(forKey: token),
                  !holds.values.contains(where: { $0.isSame(as: machine) }) else { return }
            lower(machine)
        }
    }

    func forEachMachine(of hostEnvironmentID: String, _ body: (Machine) -> Void) {
        lock.withLock {
            var sent: Set<String> = []
            for machine in holds.values where machine.hostEnvironmentID == hostEnvironmentID {
                if sent.insert(machine.nodeID).inserted { body(machine) }
            }
        }
    }
}

extension LiveGoatCoreClient {
    /// Returns nil for a thread on a machine this phone reaches itself. Release the token when the screen leaves.
    func holdThreadMachineInterest(threadID: String, machineID: String?) -> UUID? {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let nodeID = target.remoteMachineNodeID else { return nil }
        let machine = ThreadMachineInterestHolds.Machine(
            hostEnvironmentID: target.transportEnvironmentID, nodeID: nodeID, name: target.remoteMachineName ?? nodeID
        )
        return socketGovernor.threadInterest.add(machine, raise: raiseThreadMachineInterest)
    }

    func releaseThreadMachineInterest(_ token: UUID) {
        socketGovernor.threadInterest.remove(token) { machine in
            sendMachineFrame("set_machine_interest", machine: machine, level: .summary)
        }
    }

    /// A new socket to the relaying host starts with every machine at summary.
    func resendThreadMachineInterest(environmentID: String) {
        socketGovernor.threadInterest.forEachMachine(of: environmentID, raiseThreadMachineInterest)
    }

    private func raiseThreadMachineInterest(_ machine: ThreadMachineInterestHolds.Machine) {
        sendMachineFrame("open_machine", machine: machine, level: nil)
        sendMachineFrame("set_machine_interest", machine: machine, level: .visible)
    }

    private func sendMachineFrame(
        _ type: String, machine: ThreadMachineInterestHolds.Machine, level: NativeMachineInterestLevel?
    ) {
        var frame: [String: Any] = [
            "type": type, "reqId": UUID().uuidString, "clientRequestId": UUID().uuidString,
            "machine": RemoteMachineWireTarget(nodeID: machine.nodeID, name: machine.name).wireObject,
        ]
        if let level { frame["level"] = level.rawValue }
        do {
            try sendFireAndForgetFrame(
                environmentID: machine.hostEnvironmentID, frameJSON: LiveGoatCoreClientProjections.encodeJSON(frame)
            )
        } catch {
            // An offline host gets the held machines again when its socket connects.
            GoatCoreLog.info("\(type) not sent env=\(machine.hostEnvironmentID): \(error.localizedDescription)")
        }
    }
}
