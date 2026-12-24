import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class MachineCheckTests: XCTestCase {
    /// A phone with its own connection to the machine, which takes the check.
    private func world(_ reply: @escaping @Sendable (_ op: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?)) -> SealedWorld {
        let world = SealedWorld()
        world.client.lock.withLock { world.client.socketIDByEnv[world.mac] = "s-mac" }
        world.client.socketKeys.note(socketID: "s-mac", noisePubB64: testKey(2))
        SecretIntakeCapability.shared.record(["type": "host_status", "secretIntake": true, "machineCheck": true], environmentID: world.mac)
        world.bridge.identityNoisePubB64 = testKey(3)
        world.bridge.rpcStructuredResponder = { _, params in
            let request = LiveGoatCoreClientProjections.parseJSONObject(params)?["request"] as? [String: Any]
            return reply(request?["op"] as? String ?? "")
        }
        return world
    }

    private nonisolated static func answer(_ op: String, noise: UInt8 = 2) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
        switch op {
        case "start": (true, #"{"machineCheck":{"step":"opened","runId":"run_1","hostSignPub":"\#(testKey(7))","hostNoisePub":"\#(testKey(noise))","commit":"\#(testKey(8))","expiresAt":1797900600000}}"#, nil, nil)
        case "reveal": (true, #"{"machineCheck":{"step":"revealed","nonce":"\#(testKey(6))"}}"#, nil, nil)
        default: (true, #"{"machineCheck":{"step":"ended"}}"#, nil, nil)
        }
    }

    private func ops(_ world: SealedWorld) -> [String] {
        world.sent("machine_check").compactMap { (LiveGoatCoreClientProjections.parseJSONObject($0)?["request"] as? [String: Any])?["op"] as? String }
    }

    private func model(_ world: SealedWorld, now: @escaping () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }) -> MachineCheckModel {
        MachineCheckModel(machine: "Studio", start: { try await world.client.startMachineCheck(environmentID: world.mac) }, nowMs: now)
    }

    func testMatchingDigitsPinTheMachine() async throws {
        let world = world { Self.answer($0) }, model = model(world)
        await model.begin()
        guard case .comparing(let code, _) = model.phase else { return XCTFail("\(model.phase)") }
        XCTAssertEqual(code, "481516")
        XCTAssertNil(world.client.machinePins.pin(nodeID: "macnode"), "showing digits stores nothing")
        await model.matches()
        XCTAssertEqual(model.phase, .checked)
        let pin = world.client.machinePins.pin(nodeID: "macnode")
        XCTAssertEqual(pin?.source, .sasVerified)
        XCTAssertEqual(pin?.environmentID, world.mac)
        XCTAssertEqual(pin?.confirmedName, "Studio")
        XCTAssertEqual(ops(world), ["start", "reveal", "end"])
        XCTAssertTrue(world.bridge.recordedRPCs.allSatisfy { $0.socketID == "s-mac" }, "never through the hub")
        XCTAssertFalse(world.sent("machine_check").contains { $0.contains("481516") }, "the digits stay on the screens")
        // The route behind the hub is sealed from now on.
        world.reply(offer: world.offer())
        guard case .sealed = try await world.open().reply else { return XCTFail("still locked") }
    }

    func testDifferentDigitsAndAClosedSheetPinNothing() async {
        for action in [{ (model: MachineCheckModel) in await model.differs() }, { await model_close($0) }] {
            let world = world { Self.answer($0) }, model = model(world)
            await model.begin()
            await action(model)
            await model.matches()
            XCTAssertNil(world.client.machinePins.pin(nodeID: "macnode"))
            XCTAssertEqual(ops(world), ["start", "reveal", "end"], "the digits leave the machine's screen")
        }
    }

    func testTheDigitsGoAwayAfterTheirTime() async {
        let world = world { Self.answer($0) }
        var now = Int64(Date().timeIntervalSince1970 * 1000)
        let model = model(world, now: { now })
        await model.begin()
        XCTAssertGreaterThan(model.secondsLeft(), 100)
        await model.expireIfDue()
        guard case .comparing = model.phase else { return XCTFail("too early") }
        now += 125_000
        await model.matches()
        XCTAssertEqual(model.phase, .problem(.expired), "a late yes counts for nothing")
        XCTAssertNil(world.client.machinePins.pin(nodeID: "macnode"))
        await model.begin()
        now += 125_000
        await model.expireIfDue()
        XCTAssertEqual(model.phase, .problem(.expired))
    }

    func testEveryRefusalHasItsOwnNextStep() async {
        let cases: [(String, MachineCheckProblem)] = [
            ("window_not_open", .windowNotOpen), ("machine_check_busy", .busy), ("machine_check_limit", .tooMany), ("not_available", .notSupported),
            ("machine_check_over", .expired), ("invalid_request", .failed), ("not_allowed", .notSupported),
        ]
        var texts: Set<String> = []
        for (reason, problem) in cases {
            XCTAssertEqual(LiveGoatCoreClient.machineCheckProblem(LiveStructuredRPCError(reason: reason, message: "raw host text")), problem, reason)
            let ko = SecretVaultL10n.machineCheck(problem, machine: "Studio", locale: Locale(identifier: "ko_KR"))
            let en = SecretVaultL10n.machineCheck(problem, machine: "Studio", locale: Locale(identifier: "en_US"))
            XCTAssertNotEqual(ko, en)
            XCTAssertFalse(en.contains(reason) || en.contains("raw host text"))
            texts.insert(en)
        }
        XCTAssertEqual(texts.count, 6)
    }

    func testOtherKeysAndAMissingConnectionStopTheCheck() async {
        let swapped = world { Self.answer($0, noise: 9) }, model = model(swapped)
        await model.begin()
        XCTAssertEqual(model.phase, .problem(.otherMachine))
        XCTAssertEqual(ops(swapped), ["start", "end"], "nothing is revealed to it")

        // The connection was opened with another key than the record has now.
        let moved = world { Self.answer($0) }
        moved.client.socketKeys.note(socketID: "s-mac", noisePubB64: testKey(9))
        let second = self.model(moved)
        await second.begin()
        XCTAssertEqual(second.phase, .problem(.otherMachine))

        let offline = world { Self.answer($0) }
        offline.client.lock.withLock { offline.client.socketIDByEnv[offline.mac] = nil }
        let third = self.model(offline)
        await third.begin()
        XCTAssertEqual(third.phase, .problem(.offline))
        XCTAssertTrue(ops(offline).isEmpty, "the hub is no way around it")
    }

    func testARecordThatChangedMeanwhileIsNotPinned() async {
        let world = world { Self.answer($0) }, model = model(world)
        await model.begin()
        world.client.lock.withLock { world.client.pairedMachines[world.mac] = SealedWorld.record(world.mac, "othernode", 4, "Other") }
        await model.matches()
        XCTAssertEqual(model.phase, .problem(.otherMachine))
        XCTAssertNil(world.client.machinePins.pin(environmentID: world.mac))
    }

    // MARK: Key at the hub

    private struct Owner: BiometricApprovalAuthorizer {
        var outcome = BiometricAuthorizationOutcome.authorized
        func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
    }

    func testTheSetupStepFollowsTheHubsAnswer() async {
        func error(_ code: String, _ generation: Int? = nil) -> QrApprovalServerError { QrApprovalServerError(status: 400, code: code, message: "", pairingGen: generation) }
        let cases: [(Result<QrApprovalKeyBindingResult, QrApprovalServerError>, SealingSetupModel.Phase)] = [
            (.success(.pendingOwnerConfirmation), .approveOnComputer), (.success(.alreadyBoundSameKey), .machineIsOlder),
            (.failure(error("missing_mesh_id")), .pairAgain), (.failure(error("missing_account_id")), .pairAgain), (.failure(error("http_500")), .failed),
        ]
        for (answer, phase) in cases {
            let model = SealingSetupModel(hub: "Hub", hubID: "h", owner: Owner()) { _ in try answer.get() }
            await model.register()
            XCTAssertEqual(model.phase, phase)
        }
        var generations: [Int] = []
        let counted = SealingSetupModel(hub: "Hub", hubID: "h", owner: Owner()) { generation in
            generations.append(generation)
            if generation == 0 { throw error("pairing_gen_mismatch", 4) }
            return .pendingOwnerConfirmation
        }
        await counted.register()
        XCTAssertEqual(generations, [0, 4])
        XCTAssertEqual(counted.phase, .approveOnComputer)
        let cancelled = SealingSetupModel(hub: "Hub", hubID: "h", owner: Owner(outcome: .cancelled)) { _ in XCTFail("asked the hub"); return .alreadyBoundSameKey }
        await cancelled.register()
        XCTAssertEqual(cancelled.phase, .ready)
    }
}

@MainActor private func model_close(_ model: MachineCheckModel) async { await model.close() }
