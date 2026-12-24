import Foundation

extension LiveGoatCoreClient {
    private static func nowMs() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    /// Decides for a machine behind a hub. Everything but a full pass keeps the lock that the report already gave.
    func applySealingRule(
        to check: inout SecretIntakeCheck, intake: SecretIntake, targetID: String, hubID: String,
        threadID: String, requestID: String, request: SecretRequestFacts
    ) {
        let rule = SecretSealingRule(
            targetID: targetID, hubID: hubID,
            record: { id in self.lock.withLock { self.pairedMachines[id] } }, pin: { self.machinePins.pin(nodeID: $0) },
            sealing: secretSealing, takesCodeCheck: canCheckMachine(targetID), deviceID: frames.phoneID(for: hubID)
        )
        let facts = intake.offerJSON.map {
            SecretOfferFacts(offerJSON: $0, threadID: threadID, requestID: requestID, kind: request.kind,
                             delivery: request.delivery, origin: request.origin, nowMs: Self.nowMs())
        }
        switch rule.decide(offer: facts) {
        case .sealed(var machine, let ticket):
            machine.fileTtlSeconds = intake.fileTtlSeconds
            check.reply = .sealed(machine)
            check.ticket = ticket
            check.machineName = machine.name
        case .offerRefused:
            check.reply = .offerRefused
            check.way = .scan(environmentID: targetID)
        case .trustHub(let way):
            check.way = way
        }
    }

    /// A direct machine whose key was never compared, as the machine says. A valid pin is that comparison.
    func applyDirectCheck(to check: inout SecretIntakeCheck, intake: SecretIntake, environmentID: String) {
        guard let keys = lock.withLock({ pairedMachines[environmentID] }).flatMap(MachineKeys.init) else { return }
        if let pin = machinePins.pin(nodeID: keys.nodeID), secretSealing.isValid(pin, target: keys, hub: nil) {
            check.reply = .intake(SecretIntake(
                route: SecretRouteTrust(tier: .directEncrypted, targetMachine: intake.route.targetMachine),
                allowsPhoneVaultSave: intake.allowsPhoneVaultSave, fileTtlSeconds: intake.fileTtlSeconds, origin: intake.origin
            ))
        } else {
            check.way = canCheckMachine(environmentID) ? .checkCode(environmentID: environmentID) : .scan(environmentID: environmentID)
        }
    }

    func sendSealedAnswer(
        threadID: String, requestID: String, submission: InboxSecretSubmission, expectedKind: InboxSecretRequestKind,
        ticket: SealedAnswerTicket, pin: SecretRoutePin, willSend: @escaping @MainActor @Sendable () -> Void
    ) async throws {
        let plain = try SealedSecretSender.plain(for: submission, kind: expectedKind)
        guard pin.socketID != nil, secretSocketID(pin.environmentID) == pin.socketID else {
            plain.wipe()
            throw SecretRouteMoved()
        }
        let envelope = try await SealedSecretSender(signer: secretSigner).envelope(plain, ticket: ticket)
        guard let fields = LiveGoatCoreClientProjections.parseJSONObject(envelope) else { throw SealedAnswerError.notSealed }
        // The prompt can stay open for long. Once more before anything leaves.
        guard secretSocketID(pin.environmentID) == pin.socketID else { throw SecretRouteMoved() }
        await willSend()
        let raw: String?
        do {
            raw = try await sendSecretCall("answer_secret_envelope", threadID: threadID, fields: ["requestId": requestID, "envelope": fields],
                                           namesThread: true, pin: pin)
        } catch let error as SecretRouteMoved {
            throw error
        } catch let error as LiveStructuredRPCError where Self.refusedBeforeUse.contains(error.reason) {
            throw error
        } catch {
            throw SealedAnswerError.unclear
        }
        guard Self.isReceipt(raw, for: requestID) else { throw SealedAnswerError.unclear }
    }

    /// The request was over before this answer came.
    private static let refusedBeforeUse: Set<String> = ["already_answered", "secret_request_not_open", "not_found", "request_not_found", "agent_stopped"]

    private static func isReceipt(_ raw: String?, for requestID: String) -> Bool {
        guard let root = raw.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
              let receipt = ((root["value"] as? [String: Any]) ?? root)["secretReceipt"] as? [String: Any] else { return false }
        return receipt["requestId"] as? String == requestID && receipt["outcome"] as? String == "accepted"
    }
}
