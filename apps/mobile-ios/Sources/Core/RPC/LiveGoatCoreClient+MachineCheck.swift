import Foundation

/// Why a check with six digits did not go on. Each has its own next step on the screen.
enum MachineCheckProblem: Error, Equatable {
    /// This phone has no connection of its own to the machine.
    case offline
    /// The GOAT window on the machine is not open, so nobody could see the digits.
    case windowNotOpen
    case busy
    case tooMany
    case notSupported
    /// Other keys than the saved ones.
    case otherMachine
    case expired
    case notSaved
    case failed
}

/// One check that shows its digits on both screens. Only `confirm` stores something.
struct MachineCheckSession: Sendable {
    let machine: String
    let code: String
    /// On this phone's clock.
    let expiresAtMs: Int64
    let confirm: @Sendable () throws -> Void
    let end: @Sendable () async -> Void
}

protocol MachineCheckClient: Sendable {
    func startMachineCheck(environmentID: String) async throws -> MachineCheckSession
}

extension LiveGoatCoreClient: MachineCheckClient {
    static let machineCheckLifetimeMs: Int64 = 2 * 60 * 1000

    /// The machine takes the check, and this phone is connected to it without a hub in between.
    func canCheckMachine(_ environmentID: String) -> Bool {
        SecretIntakeCapability.shared.takesCodeCheck(environmentID)
            && lock.withLock { pairedMachines[environmentID] != nil && socketIDByEnv[environmentID] != nil && !revokedEnvIDs.contains(environmentID) }
    }

    func startMachineCheck(environmentID: String) async throws -> MachineCheckSession {
        let (record, socketID) = lock.withLock { (pairedMachines[environmentID], socketIDByEnv[environmentID]) }
        guard let record, let saved = MachineKeys(record), let socketID, let sessionKey = socketKeys.key(socketID: socketID).flatMap(MachineKeys.canonicalKey)
        else { throw MachineCheckProblem.offline }
        guard canCheckMachine(environmentID) else { throw MachineCheckProblem.notSupported }
        guard let phone = try? LiveGoatCoreClientPairing.loadPhoneIdentity(for: record, bridge: bridge, store: machineStore),
              let phoneKey = MachineKeys.canonicalKey(phone.noisePubB64) else { throw MachineCheckProblem.failed }

        let startedMs = Int64(Date().timeIntervalSince1970 * 1000)
        let opened = try Self.machineCheckOpened(await machineCheckCall(["op": "start"], environmentID: environmentID, socketID: socketID))
        let end: @Sendable () async -> Void = { [weak self] in
            _ = try? await self?.machineCheckCall(["op": "end", "runId": opened.runID], environmentID: environmentID, socketID: socketID)
        }
        do {
            let run = try secretSealing.startCheck(opened, saved: saved, sessionNoisePubB64: sessionKey, phoneNoisePubB64: phoneKey, nowMs: startedMs)
            let revealed = try await machineCheckCall(["op": "reveal", "runId": opened.runID, "nonce": run.phoneNonceB64],
                                                      environmentID: environmentID, socketID: socketID)
            guard revealed["step"] as? String == "revealed", let hostNonce = revealed["nonce"] as? String else { throw MachineCheckProblem.failed }
            let code = try run.code(hostNonceB64: hostNonce, nowMs: Int64(Date().timeIntervalSince1970 * 1000))
            return MachineCheckSession(
                machine: record.displayName, code: code, expiresAtMs: startedMs + Self.machineCheckLifetimeMs,
                confirm: { [weak self] in
                    guard let self else { throw MachineCheckProblem.failed }
                    do {
                        let keys = try run.confirmedKeys(hostNonceB64: hostNonce, nowMs: Int64(Date().timeIntervalSince1970 * 1000))
                        // The record can change while the digits are on the screen.
                        guard self.lock.withLock({ self.pairedMachines[environmentID] }).flatMap(MachineKeys.init) == keys else {
                            throw MachineCheckProblem.otherMachine
                        }
                        guard self.machinePins.save(MachinePinEntry(keys: keys, source: .sasVerified, confirmedName: record.displayName)) else {
                            throw MachineCheckProblem.notSaved
                        }
                    } catch { throw Self.machineCheckProblem(error) }
                },
                end: end
            )
        } catch {
            await end()
            throw Self.machineCheckProblem(error)
        }
    }

    private func machineCheckCall(_ request: [String: Any], environmentID: String, socketID: String) async throws -> [String: Any] {
        do {
            // The socket is this phone's own to the machine. Another one, such as a hub's, ends the call before it is sent.
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: environmentID, method: "machine_check", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": request]),
                clientRequestID: UUID().uuidString, timeoutMs: 10_000, expectedSocketID: socketID
            )
            guard let root = raw.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
                  let reply = ((root["value"] as? [String: Any]) ?? root)["machineCheck"] as? [String: Any] else { throw MachineCheckProblem.failed }
            return reply
        } catch { throw Self.machineCheckProblem(error) }
    }

    static func machineCheckOpened(_ reply: [String: Any]) throws -> MachineCheckOpened {
        guard reply["step"] as? String == "opened", let runID = reply["runId"] as? String, let sign = reply["hostSignPub"] as? String,
              let noise = reply["hostNoisePub"] as? String, let commit = reply["commit"] as? String,
              let expires = (reply["expiresAt"] as? NSNumber)?.int64Value else { throw MachineCheckProblem.failed }
        return MachineCheckOpened(runID: runID, hostSignPubB64: sign, hostNoisePubB64: noise, commitB64: commit, expiresAtMs: expires)
    }

    static func machineCheckProblem(_ error: any Error) -> MachineCheckProblem {
        switch error {
        case let problem as MachineCheckProblem: problem
        case let failure as MachineCheckFailure:
            switch failure {
            case .otherMachine: .otherMachine
            case .expired: .expired
            case .unavailable: .notSupported
            case .broken: .failed
            }
        case let refusal as LiveStructuredRPCError:
            switch refusal.reason {
            case "window_not_open": .windowNotOpen
            case "machine_check_busy": .busy
            case "machine_check_limit": .tooMany
            case "machine_check_over": .expired
            case "not_available", "not_allowed": .notSupported
            default: .failed
            }
        case GoatCoreError.environmentOffline: .offline
        default: .failed
        }
    }
}

extension CutoverGatedGoatCoreClient: MachineCheckClient {
    func startMachineCheck(environmentID: String) async throws -> MachineCheckSession {
        try await gated("checking a machine") { client in
            guard let checks = client as? any MachineCheckClient else { throw MachineCheckProblem.notSupported }
            return try await checks.startMachineCheck(environmentID: environmentID)
        }
    }
}

extension DeferredLiveGoatCoreClient: MachineCheckClient {
    func startMachineCheck(environmentID: String) async throws -> MachineCheckSession {
        guard let checks = resolveForPenPairing() as? any MachineCheckClient else { throw MachineCheckProblem.notSupported }
        return try await checks.startMachineCheck(environmentID: environmentID)
    }
}
