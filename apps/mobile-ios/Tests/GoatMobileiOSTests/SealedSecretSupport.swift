import CryptoKit
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Never a real value. Tests look for it in everything that left the phone.
let sealedCanary = "canary-7Q2x-not-a-secret"

func testKey(_ byte: UInt8) -> String { QrApprovalCrypto.encodeBase64URL(Data(repeating: byte, count: 32)) }

/// Stands for the shared Rust code where it is not linked. It keeps the same rules on readable data.
final class FakeSealing: SecretSealing, @unchecked Sendable {
    private let lock = NSLock()
    private var preparedValues: [Data] = []
    private var discards = 0
    var checkError: MachineCheckFailure?

    var prepared: [Data] { lock.withLock { preparedValues } }
    var discardCount: Int { lock.withLock { discards } }

    func isValid(_ pin: MachinePinEntry, target: MachineKeys, hub: MachineKeys?) -> Bool {
        pin.environmentID == target.environmentID && pin.nodeID == target.nodeID && pin.noisePubB64 == target.noisePubB64
            && hub.map { $0.environmentID != target.environmentID && $0.nodeID != target.nodeID } ?? true
    }

    func verify(_ facts: SecretOfferFacts, pinnedNodeID: String) throws -> any VerifiedOffer {
        guard let meta = LiveGoatCoreClientProjections.parseJSONObject(facts.offerJSON)?["meta"] as? [String: Any] else { throw SecretSealingError.refused }
        guard meta["hostId"] as? String == pinnedNodeID else { throw SecretSealingError.wrongMachine }
        guard meta["threadId"] as? String == facts.threadID, meta["requestId"] as? String == facts.requestID, meta["kind"] as? String == facts.kind,
              meta["delivery"] as? String == facts.delivery, meta["canonicalOrigin"] as? String == facts.origin else { throw SecretSealingError.wrongRequest }
        return Offer(owner: self)
    }

    func startCheck(
        _ opened: MachineCheckOpened, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Int64
    ) throws -> any MachineCheckRunning {
        if let checkError { throw checkError }
        guard opened.hostNoisePubB64 == saved.noisePubB64, sessionNoisePubB64 == saved.noisePubB64 else { throw MachineCheckFailure.otherMachine }
        return Check(saved: saved)
    }

    private struct Offer: VerifiedOffer {
        let owner: FakeSealing
        func prepare(deviceID: String, signPub: Data, plain: Data) throws -> any PreparedAnswer {
            // A real copy: the caller's bytes are gone right after this call.
            owner.lock.withLock { owner.preparedValues.append(Data(Array(plain))) }
            return Prepared(owner: owner, deviceID: deviceID)
        }
    }

    private struct Prepared: PreparedAnswer {
        let owner: FakeSealing
        let deviceID: String
        func bytesToSign() -> Data { Data("to-sign".utf8) }
        func finish(signature: Data, nowMs: Int64) throws -> String {
            LiveGoatCoreClientProjections.encodeJSON(["deviceId": deviceID, "ciphertext": "AAAA", "deviceSig": QrApprovalCrypto.encodeBase64URL(signature)])
        }
        func discard() { owner.lock.withLock { owner.discards += 1 } }
    }

    private struct Check: MachineCheckRunning {
        let saved: MachineKeys
        var phoneNonceB64: String { testKey(9) }
        func code(hostNonceB64: String, nowMs: Int64) throws -> String { "481516" }
        func confirmedKeys(hostNonceB64: String, nowMs: Int64) throws -> MachineKeys { saved }
    }
}

struct FakeApprovalSigner: SecretApprovalSigning {
    var error: SecretApprovalError?
    /// Runs while the prompt is open.
    var whileOpen: @Sendable () -> Void = {}
    func publicKey() async throws -> Data { Data(repeating: 5, count: 32) }
    func sign(_ message: Data) async throws -> Data {
        whileOpen()
        if let error { throw error }
        return Data(repeating: 6, count: 64)
    }
}

/// A phone that is paired with a hub, and knows a machine behind it. Ids are new in every world, because support for sealed
/// answers is remembered for the whole app.
@MainActor
final class SealedWorld {
    let hub = "env-hub-\(UUID().uuidString.prefix(8).lowercased())"
    let mac = "env-mac-\(UUID().uuidString.prefix(8).lowercased())"
    let hubNode = "hubnode", macNode = "macnode"
    let bridge = FakeNativeClientBridge()
    let keychain = InMemoryKeychainForRealHub()
    let sealing = FakeSealing()
    let client: LiveGoatCoreClient
    var facts = SecretRequestFacts(kind: "login", origin: "https://a.example")

    init(machines: ((_ world: (hub: String, mac: String)) -> [PersistedPairedMachineRecord])? = nil) {
        let store = NativePairedMachineStore(backend: keychain)
        let records = machines?((hub, mac)) ?? [Self.record(hub, "hubnode", 1, "Hub"), Self.record(mac, "macnode", 2, "Studio")]
        store.savePairedMachines(records)
        client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.secretSealing = sealing
        client.secretSigner = FakeApprovalSigner()
        client.lock.withLock { client.socketIDByEnv = [hub: "s-hub"] }
        client.frames.phoneIDByEnv[hub] = "phone-at-hub"
        SecretIntakeCapability.shared.record(["type": "host_status", "secretIntake": true], environmentID: hub)
        reply()
    }

    /// The machine behind the hub is pinned, and its offer is good.
    static func sealing(receipt: Bool = true) -> SealedWorld {
        let world = SealedWorld()
        world.pinMac()
        world.reply(offer: world.offer(), receipt: receipt)
        return world
    }

    static func record(_ environmentID: String, _ nodeID: String, _ key: UInt8, _ name: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(environmentID: environmentID, nodeID: nodeID, displayName: name, remoteNoisePubB64: testKey(key),
                                     relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct")
    }

    var threadID: String { "\(hub)::goat2-remote:\(mac):thr-1" }

    func pinMac(environmentID: String? = nil, node: String = "macnode", key: UInt8 = 2, source: MachinePinSource = .sasVerified) {
        client.machinePins.save(MachinePinEntry(
            keys: MachineKeys(environmentID: environmentID ?? mac, nodeID: node, noisePubB64: testKey(key))!, source: source, confirmedName: "Studio"
        ))
    }

    func offer(host: String = "macnode", request: String = "r1") -> [String: Any] {
        ["meta": ["hostId": host, "threadId": "thr-1", "requestId": request, "kind": "login", "canonicalOrigin": "https://a.example"],
         "hostSignPub": testKey(7), "hostSig": "AA"]
    }

    /// What the hub passes back. The real host names no pen lock on a sealed hop.
    func reply(offer: [String: Any]? = nil, kind: String = "hub_forwarded_sealed", receipt: Bool = true, extra: [String: Any] = [:]) {
        var intake: [String: Any] = ["routeTrust": ["kind": kind, "targetMachine": "x", "hubName": "y"]]
        intake["offer"] = offer
        intake.merge(extra) { $1 }
        let opened = LiveGoatCoreClientProjections.encodeJSON(["secretIntake": intake])
        bridge.rpcStructuredResponder = { method, params in
            switch method {
            case "open_secret_intake": (true, opened, nil, nil)
            case "answer_secret_envelope":
                receipt ? (true, #"{"secretReceipt":{"requestId":"r1","outcome":"accepted"}}"#, nil, nil) : (false, nil, "timeout", "timed out")
            default: (true, "{}", nil, nil)
            }
        }
    }

    func open() async throws -> SecretIntakeCheck {
        try await client.openSecretIntake(threadID: threadID, requestID: "r1", request: facts)
    }

    let login = InboxSecretSubmission(username: "jun", password: sealedCanary)

    func send(_ check: SecretIntakeCheck, submission: InboxSecretSubmission? = nil, willSend: @escaping @MainActor @Sendable () -> Void = {}) async throws {
        try await client.sendSealedAnswer(
            threadID: threadID, requestID: "r1", submission: submission ?? login, expectedKind: submission == nil ? .login : .value,
            ticket: try XCTUnwrap(check.ticket), pin: try XCTUnwrap(check.pin), willSend: willSend
        )
    }

    func sent(_ method: String) -> [String] { bridge.recordedRPCs.filter { $0.method == method }.map(\.paramsJSON) }

    /// Every call that carries an answer, sealed or not.
    var answers: Int { sent("answer_secret_envelope").count + sent("answer_secret_request").count }
}
