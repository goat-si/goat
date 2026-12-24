import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Why nothing was sealed. It never carries input.
enum SecretSealingError: Error, Equatable {
    case unavailable, wrongMachine, wrongRequest, expired, tooLong, refused
}

/// The request as this phone shows it, with the offer as it came.
struct SecretOfferFacts: Sendable, Equatable {
    let offerJSON: String
    let threadID: String
    let requestID: String
    let kind: String
    let delivery: String?
    let origin: String?
    let nowMs: Int64
}

/// An offer that passed every check. Only this can seal.
protocol VerifiedOffer: Sendable {
    /// `plain` is only read during the call.
    func prepare(deviceID: String, signPub: Data, plain: Data) throws -> any PreparedAnswer
}

/// Ciphertext that still needs the phone's signature.
protocol PreparedAnswer: Sendable {
    func bytesToSign() -> Data
    /// The envelope object for `answer_secret_envelope`. It works once.
    func finish(signature: Data, nowMs: Int64) throws -> String
    func discard()
}

enum MachineCheckFailure: Error, Equatable {
    case unavailable, otherMachine, expired, broken
}

struct MachineCheckOpened: Sendable, Equatable {
    let runID: String
    let hostSignPubB64: String
    let hostNoisePubB64: String
    let commitB64: String
    let expiresAtMs: Int64
}

/// The phone's side of one check with six digits.
protocol MachineCheckRunning: Sendable {
    var phoneNonceB64: String { get }
    func code(hostNonceB64: String, nowMs: Int64) throws -> String
    /// The keys to pin, once the person said that the digits match.
    func confirmedKeys(hostNonceB64: String, nowMs: Int64) throws -> MachineKeys
}

/// The shared Rust code that decides about pins, offers and digits. Tests replace it.
protocol SecretSealing: Sendable {
    func isValid(_ pin: MachinePinEntry, target: MachineKeys, hub: MachineKeys?) -> Bool
    /// `pinnedNodeID` comes from this phone's pin, never from the offer, a machine list or a hub.
    func verify(_ facts: SecretOfferFacts, pinnedNodeID: String) throws -> any VerifiedOffer
    func startCheck(_ opened: MachineCheckOpened, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Int64) throws -> any MachineCheckRunning
}

#if canImport(GoatClientCore)
struct RustSecretSealing: SecretSealing {
    func isValid(_ pin: MachinePinEntry, target: MachineKeys, hub: MachineKeys?) -> Bool {
        machinePinIsValid(
            pin: MachinePin(environmentId: pin.environmentID, nodeId: pin.nodeID, noisePubB64: pin.noisePubB64,
                            provenance: pin.source == .directPaired ? .directPaired : .sasVerified),
            target: Self.record(target), hub: hub.map(Self.record)
        )
    }

    func verify(_ facts: SecretOfferFacts, pinnedNodeID: String) throws -> any VerifiedOffer {
        try Self.sealing {
            RustVerifiedOffer(offer: try verifySecretOffer(check: SecretOfferCheck(
                offerJson: facts.offerJSON, pinnedNodeId: pinnedNodeID, threadId: facts.threadID, requestId: facts.requestID,
                kind: facts.kind, delivery: facts.delivery, canonicalOrigin: facts.origin, nowMs: facts.nowMs
            )))
        }
    }

    func startCheck(
        _ opened: MachineCheckOpened, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Int64
    ) throws -> any MachineCheckRunning {
        try Self.checking {
            RustMachineCheck(run: try startMachineCheck(
                opening: MachineCheckOpening(runId: opened.runID, hostSignPubB64: opened.hostSignPubB64,
                                             hostNoisePubB64: opened.hostNoisePubB64, commitB64: opened.commitB64),
                saved: Self.record(saved), sessionNoisePubB64: sessionNoisePubB64, phoneNoisePubB64: phoneNoisePubB64, nowMs: nowMs
            ))
        }
    }

    private static func record(_ keys: MachineKeys) -> MachineRecordKeys {
        MachineRecordKeys(environmentId: keys.environmentID, nodeId: keys.nodeID, noisePubB64: keys.noisePubB64)
    }

    /// The core's own errors stay behind this line.
    fileprivate static func sealing<T>(_ work: () throws -> T) throws -> T {
        do { return try work() } catch let error as SecretSealFfiError {
            switch error {
            case .WrongHost: throw SecretSealingError.wrongMachine
            case .WrongRequest: throw SecretSealingError.wrongRequest
            case .Expired: throw SecretSealingError.expired
            case .TooLong: throw SecretSealingError.tooLong
            default: throw SecretSealingError.refused
            }
        } catch { throw SecretSealingError.refused }
    }

    fileprivate static func checking<T>(_ work: () throws -> T) throws -> T {
        do { return try work() } catch let error as MachineCheckFfiError {
            switch error {
            case .OtherMachine: throw MachineCheckFailure.otherMachine
            case .Expired: throw MachineCheckFailure.expired
            default: throw MachineCheckFailure.broken
            }
        } catch { throw MachineCheckFailure.broken }
    }
}

private struct RustVerifiedOffer: VerifiedOffer {
    let offer: VerifiedSecretOffer
    func prepare(deviceID: String, signPub: Data, plain: Data) throws -> any PreparedAnswer {
        try RustSecretSealing.sealing { RustPreparedAnswer(envelope: try offer.prepare(deviceId: deviceID, deviceSignPub: signPub, plain: plain)) }
    }
}

private struct RustPreparedAnswer: PreparedAnswer {
    let envelope: PreparedSecretEnvelope
    func bytesToSign() -> Data { envelope.bytesToSign() }
    func finish(signature: Data, nowMs: Int64) throws -> String {
        try RustSecretSealing.sealing { try envelope.finish(signature: signature, nowMs: nowMs) }
    }
    func discard() { envelope.discard() }
}

private struct RustMachineCheck: MachineCheckRunning {
    let run: MachineCheckRun
    var phoneNonceB64: String { run.phoneNonceB64() }
    func code(hostNonceB64: String, nowMs: Int64) throws -> String {
        try RustSecretSealing.checking { try run.code(hostNonceB64: hostNonceB64, nowMs: nowMs) }
    }
    func confirmedKeys(hostNonceB64: String, nowMs: Int64) throws -> MachineKeys {
        let pin = try RustSecretSealing.checking { try run.confirmed(hostNonceB64: hostNonceB64, nowMs: nowMs) }
        guard let keys = MachineKeys(environmentID: pin.environmentId, nodeID: pin.nodeId, noisePubB64: pin.noisePubB64) else {
            throw MachineCheckFailure.broken
        }
        return keys
    }
}
#else
/// A build without the shared core seals nothing and trusts no pin.
struct RustSecretSealing: SecretSealing {
    func isValid(_ pin: MachinePinEntry, target: MachineKeys, hub: MachineKeys?) -> Bool { false }
    func verify(_ facts: SecretOfferFacts, pinnedNodeID: String) throws -> any VerifiedOffer { throw SecretSealingError.unavailable }
    func startCheck(
        _ opened: MachineCheckOpened, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Int64
    ) throws -> any MachineCheckRunning { throw MachineCheckFailure.unavailable }
}
#endif
