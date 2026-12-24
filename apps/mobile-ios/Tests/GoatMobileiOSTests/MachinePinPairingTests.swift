import CryptoKit
import XCTest
@testable import GoatMobileiOSCore

/// What a pairing does to the check of a computer.
@MainActor
final class MachinePinPairingTests: XCTestCase {
    private let sas = Data((0x21...0x40).map(UInt8.init))

    /// The invite of one computer. Its seed decides the node id and the Noise key.
    private func link(seed: UInt8) -> String {
        var bytes = Data([2]) + Data((0..<16).map { seed &+ $0 }) + Data((0..<32).map { seed &+ 16 &+ $0 }) + Data((0..<32).map { seed &+ 48 &+ $0 })
        withUnsafeBytes(of: UInt32(Date().timeIntervalSince1970 + 600).bigEndian) { bytes.append(contentsOf: $0) }
        let relay = Data("wss://158-180-76-7.sslip.io".utf8)
        bytes += Data([1, UInt8(relay.count)]) + relay + Data([1, 4, 100, 64, 1, seed, 0xB7, 0xAD])
        return "goat2://pair?pen=" + QrApprovalCrypto.encodeBase64URL(bytes)
    }

    private func invite(_ link: String) throws -> ParsedPenQrPayload {
        guard case .penQR(let qr) = try PairingLinkParser.parse(link) else { throw PenPairingFailure.decode(.link) }
        return qr
    }

    private func makeClient(_ keychain: InMemoryKeychainForRealHub = InMemoryKeychainForRealHub()) -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let sasB64 = QrApprovalCrypto.encodeBase64URL(sas)
        bridge.pairOpenResponder = { _, index in PenPairingOpenedRecord(handleID: "pair-\(index)", sasCode: "123456", sasB64: sasB64) }
        answer(bridge, environmentID: "env-mac", label: "Studio")
        return (LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: NativePairedMachineStore(backend: keychain), enableNetworkMonitor: false), bridge)
    }

    private func answer(_ bridge: FakeNativeClientBridge, environmentID: String, label: String) {
        bridge.pairHttpResponder = { method, _, _ in
            method == "POST" ? PenPairingHttpResponse(status: 202, bodyText: "{}")
                : PenPairingHttpResponse(status: 200, bodyText: "{\"environmentId\":\"\(environmentID)\",\"label\":\"\(label)\"}")
        }
    }

    private func pair(_ client: LiveGoatCoreClient, _ link: String, _ source: PenPairingContext.Source, replace: Bool = false) async throws -> [CheckedMachineReplacement] {
        final class Asked: @unchecked Sendable { var questions: [CheckedMachineReplacement] = [] }
        let asked = Asked()
        let context = PenPairingContext(source: source) { asked.questions.append($0); return replace }
        defer { _ = asked }
        do { _ = try await client.pairPenLink(link, context: context, isCurrent: nil, onVerificationCode: { _ in }) } catch {
            if asked.questions.isEmpty { throw error }
        }
        return asked.questions
    }

    func testOnlyACameraScanChecksTheComputer() async throws {
        let (client, _) = makeClient()
        let link = link(seed: 10), qr = try invite(link)
        _ = try await pair(client, link, .link)
        XCTAssertNotNil(client.lock.withLock { client.pairedMachines["env-mac"] })
        XCTAssertNil(client.machinePins.pin(nodeID: qr.nodeID), "a pasted link checks nothing")
        _ = try await pair(client, link, .camera)
        let pin = try XCTUnwrap(client.machinePins.pin(nodeID: qr.nodeID))
        XCTAssertEqual(pin.source, .directPaired)
        XCTAssertEqual([pin.environmentID, pin.confirmedName, pin.noisePubB64], ["env-mac", "Studio", qr.serverNoisePubB64.filter { $0 != "=" }])
    }

    func testTheOldEntryPointsCountAsALink() async throws {
        let (client, _) = makeClient()
        let link = link(seed: 10)
        _ = try await client.pairMachine(input: .qrPayload(link))
        _ = try await client.pairPenLink(link, isCurrent: nil, onVerificationCode: { _ in })
        XCTAssertNil(client.machinePins.pin(nodeID: try invite(link).nodeID))
    }

    func testALinkKeepsTheNameAndCheckOfTheSameComputer() async throws {
        let (client, bridge) = makeClient()
        let link = link(seed: 10), qr = try invite(link)
        _ = try await pair(client, link, .camera)
        answer(bridge, environmentID: "env-mac", label: "Payroll")
        _ = try await pair(client, link, .link)
        XCTAssertEqual(client.lock.withLock { client.pairedMachines["env-mac"]?.displayName }, "Studio")
        XCTAssertEqual(client.machinePins.pin(nodeID: qr.nodeID)?.confirmedName, "Studio")
    }

    func testAnotherComputerUnderACheckedIdAsksFirst() async throws {
        let (client, bridge) = makeClient()
        let own = try invite(link(seed: 10)), other = try invite(link(seed: 90))
        _ = try await pair(client, link(seed: 10), .camera)
        answer(bridge, environmentID: "env-mac", label: "Hub")
        let refused = try await pair(client, link(seed: 90), .camera, replace: false)
        XCTAssertEqual(refused, [CheckedMachineReplacement(checkedName: "Studio", newName: "Hub")])
        XCTAssertEqual(client.lock.withLock { client.pairedMachines["env-mac"]?.nodeID }, own.nodeID)
        XCTAssertNotNil(client.machinePins.pin(nodeID: own.nodeID))
        XCTAssertNil(client.machinePins.pin(nodeID: other.nodeID))
        XCTAssertTrue(bridge.pairHttpCalls.contains { $0.path == "/api/pen/pair/cancel" }, "the other computer hears that it was not paired")

        _ = try await pair(client, link(seed: 90), .link, replace: true)
        XCTAssertEqual(client.lock.withLock { client.pairedMachines["env-mac"]?.nodeID }, other.nodeID)
        XCTAssertNil(client.machinePins.pin(environmentID: "env-mac"), "the old check is gone and a link brings no new one")
    }

    func testRemovingAComputerForgetsItsCheckFirst() async throws {
        let keychain = InMemoryKeychainForRealHub()
        let (client, _) = makeClient(keychain)
        _ = try await pair(client, link(seed: 10), .camera)
        XCTAssertTrue(keychain.values.keys.contains { $0.contains(MachinePinStore.keyPrefix) })
        _ = try await client.removeMachine(id: "env-mac")
        XCTAssertFalse(keychain.values.keys.contains { $0.contains(MachinePinStore.keyPrefix) })
        XCTAssertNil(client.lock.withLock { client.pairedMachines["env-mac"] })
    }

    func testAPinIsStoredOnlyOnThisDevice() {
        final class Backend: KeychainStorageBackend, @unchecked Sendable {
            var written: [NativeKeychainWriteItem] = []
            func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome { .notFound }
            func upsert(_ item: NativeKeychainWriteItem) -> OSStatus { written.append(item); return errSecSuccess }
            func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus { errSecInteractionNotAllowed }
        }
        let backend = Backend(), store = MachinePinStore(backend: backend)
        store.save(MachinePinEntry(keys: MachineKeys(environmentID: "e", nodeID: "n", noisePubB64: testKey(1))!, source: .sasVerified, confirmedName: "x"))
        XCTAssertFalse(backend.written.isEmpty)
        XCTAssertTrue(backend.written.allSatisfy { $0.accessibility == .whenUnlockedThisDeviceOnly })
        XCTAssertFalse(store.remove(nodeID: "n"), "a check that may still be there is not reported as gone")
    }

    func testAnUnreadableKeychainLosesNoCheck() throws {
        /// Answers as a locked phone does while `isLocked` is set, but still takes writes.
        final class Backend: KeychainStorageBackend, @unchecked Sendable {
            var items: [Data: Data] = [:], isLocked = false
            func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
                isLocked ? .interactionNotAllowed : items[query.accountData].map(KeychainLookupOutcome.found) ?? .notFound
            }
            func upsert(_ item: NativeKeychainWriteItem) -> OSStatus { items[item.accountData] = item.valueData; return errSecSuccess }
            func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus { items.removeValue(forKey: query.accountData) == nil ? errSecItemNotFound : errSecSuccess }
        }
        func entry(_ name: String, _ byte: UInt8) -> MachinePinEntry {
            MachinePinEntry(keys: MachineKeys(environmentID: "env-" + name, nodeID: name, noisePubB64: testKey(byte))!, source: .directPaired, confirmedName: name)
        }
        let backend = Backend(), store = MachinePinStore(backend: backend)
        XCTAssertTrue(store.save(entry("a", 1)))
        XCTAssertTrue(store.save(entry("b", 2)))
        backend.isLocked = true
        XCTAssertFalse(store.save(entry("c", 3)))
        XCTAssertNil(store.pin(nodeID: "a"), "an unreadable check is no check")
        XCTAssertFalse(store.remove(environmentID: "env-a", nodeID: nil), "it may still be there")
        backend.isLocked = false
        XCTAssertEqual(store.pin(environmentID: "env-a")?.confirmedName, "a")
        XCTAssertEqual(store.pin(environmentID: "env-b")?.confirmedName, "b")
        XCTAssertTrue(store.remove(environmentID: "env-a", nodeID: nil))
        XCTAssertNil(store.pin(nodeID: "a"))
        XCTAssertNotNil(store.pin(environmentID: "env-b"))
    }

    // MARK: Signing key

    func testEveryPairingRegistersTheSameSigningKey() async throws {
        let (client, bridge) = makeClient()
        bridge.pairOpenResponder = { [sas] _, _ in PenPairingOpenedRecord(handleID: "p", sasCode: "1", sasB64: QrApprovalCrypto.encodeBase64URL(sas)) }
        let key = client.approvalKey
        let noise = Data(repeating: 3, count: 32)
        let fields = LiveGoatCoreClientPairing.approvalKeyFields(key, noisePubB64: QrApprovalCrypto.encodeBase64URL(noise), sasB64: QrApprovalCrypto.encodeBase64URL(sas))
        let signPub = try XCTUnwrap(QrApprovalCrypto.decodeBase64URL(try XCTUnwrap(fields["signPub"])))
        let proof = try XCTUnwrap(QrApprovalCrypto.decodeBase64URL(try XCTUnwrap(fields["signPubProof"])))
        let transcript = Data("goat2-phone-bind-pair/v1\0".utf8) + noise + sas + signPub
        XCTAssertTrue(try Curve25519.Signing.PublicKey(rawRepresentation: signPub).isValidSignature(proof, for: transcript))
        let again = LiveGoatCoreClientPairing.approvalKeyFields(key, noisePubB64: QrApprovalCrypto.encodeBase64URL(noise), sasB64: QrApprovalCrypto.encodeBase64URL(sas))
        XCTAssertEqual(again["signPub"], fields["signPub"])
    }

    func testThePairRequestCarriesTheKeyOrGoesOnWithoutIt() async throws {
        struct NoKey: QrApprovalSigningKeyProvider {
            struct Locked: Error {}
            func publicKeyRaw32() throws -> Data { throw Locked() }
            func signTranscript(_ transcript: Data) throws -> Data { throw Locked() }
        }
        let bridge = KeyedIdentityBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let qr = try invite(link(seed: 10))
        for (key, hasKey) in [(KeychainQrApprovalSigningKeyProvider(backend: InMemoryKeychainForRealHub()) as any QrApprovalSigningKeyProvider, true), (NoKey(), false)] {
            bridge.base.pairHttpCalls = []
            _ = try LiveGoatCoreClientPairing.pairWithPenQR(qr: qr, bridge: bridge.base, store: store, approvalKey: key)
            let body = try XCTUnwrap(bridge.base.pairHttpCalls.first { $0.path == "/api/pen/pair" }?.body.flatMap(LiveGoatCoreClientProjections.parseJSONObject))
            XCTAssertEqual(body["signPub"] != nil, hasKey)
            XCTAssertEqual(body["signPubProof"] != nil, hasKey)
        }
    }

    func testTheProofUsesTheSharedTranscript() {
        func seq(_ start: UInt8) -> Data { Data((0..<32).map { start &+ $0 }) }
        let digest = SHA256.hash(data: QrApprovalCrypto.phoneBindPairV1Transcript(noisePub: seq(0x01), sas: seq(0x21), signPub: seq(0x41)))
        // The hash that the host, the web and the shared Rust code check as well.
        XCTAssertEqual(digest.map { String(format: "%02x", $0) }.joined(), "01c13c8cb542fab4b7ee4b5a13c1f326df29d02077bb508c62c082c4ca7f44e3")
    }

    // MARK: Scanning a saved computer

    func testAScanOfAnotherComputerDialsNothing() async throws {
        let own = try invite(link(seed: 10))
        for (scanned, noise, dials) in [(link(seed: 10), own.serverNoisePubB64, true), (link(seed: 90), own.serverNoisePubB64, false), (link(seed: 10), testKey(4), false)] {
            let pen = ScanService(PenPairedMachine(nodeId: "env-mac", label: "Studio", environmentId: "env-mac", relayCount: 1, penNodeID: own.nodeID, noisePubB64: noise))
            let model = PairingViewModel(
                client: SpyPairingClient(), identity: .preview, route: AddEnvironmentRoute(routeFor: "env-mac"),
                services: PairingServices(pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                                          hubStore: SpyHubStore(), isNetworkOffline: { false })
            )
            await model.load()
            await model.handleClassifiedInput(scanned, source: .qr)
            await model.activePenTask?.value
            XCTAssertEqual(pen.sources, dials ? [.camera] : [], "\(noise)")
            XCTAssertEqual(model.penError == nil, dials)
        }
    }

    func testAPastedOrOpenedLinkIsNotAScan() async throws {
        let pen = ScanService(nil)
        let model = PairingViewModel(
            client: SpyPairingClient(), identity: .preview,
            services: PairingServices(pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                                      hubStore: SpyHubStore(), isNetworkOffline: { false })
        )
        await model.load()
        for (index, source) in [PairingViewModel.InputSource.paste, .penField, .qr].enumerated() {
            await model.handleClassifiedInput(link(seed: UInt8(10 + index * 40)), source: source)
            await model.activePenTask?.value
        }
        model.startPenPairing(.payload(link(seed: 200)))
        await model.activePenTask?.value
        XCTAssertEqual(pen.sources, [.link, .link, .camera, .link])
    }
}

/// The fake bridge with the 32 real key bytes that a proof needs.
private final class KeyedIdentityBridge {
    let base = FakeNativeClientBridge()
    init() {
        base.identityNoisePubB64 = testKey(3)
        let sas = testKey(8)
        base.pairOpenResponder = { _, _ in PenPairingOpenedRecord(handleID: "p", sasCode: "123456", sasB64: sas) }
    }
}

@MainActor
private final class ScanService: PenPairingService {
    private let machine: PenPairedMachine?
    private(set) var sources: [PenPairingContext.Source] = []
    init(_ machine: PenPairedMachine?) { self.machine = machine }

    func pair(payload: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? { nil }
    func pair(payload: String, context: PenPairingContext, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? {
        sources.append(context.source)
        return nil
    }
    func resume(nodeId: String, onView: @escaping @MainActor (PenPairingView) -> Void) async throws -> PenPairingView? { nil }
    func cancelActivePairing(discardPending: Bool) async {}
    func discardPending(nodeId: String?) async {}
    func identified() async throws -> PenIdentityOutcome? { .completed }
    func pairedMachines() async throws -> [PenPairedMachine] { [machine].compactMap { $0 } }
    func pendingNodeIds() async -> [String] { [] }
    func recoverMachineIdentities() async throws {}
    func inspectInvite(payload: String) async throws -> String { "" }
}
