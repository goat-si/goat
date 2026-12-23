import Foundation

/// A machine this phone checked, and the hub that passes the sealed value on. Names are the ones this phone keeps.
struct SealedMachine: Sendable, Equatable {
    let name: String
    let nodeID: String
    let hubID: String
    let hub: String?
    var fileTtlSeconds: Int?
    var origin: String?
}

/// What the person can do so that the hub no longer has to be trusted.
enum SecretPrivateWay: Sendable, Equatable {
    /// Compare six digits over this phone's own connection to the machine.
    case checkCode(environmentID: String)
    /// Scan the code on the machine's screen. `environmentID` is nil when this phone has no record of the machine.
    case scan(environmentID: String?)
    /// The machine is checked, but the hub has no signing key of this phone, or the machine is older.
    case setUp(hubID: String)
}

/// Everything one sealed answer needs. It is made for one check of one request.
struct SealedAnswerTicket: Sendable {
    let offer: any VerifiedOffer
    /// This phone's id at the hub.
    let deviceID: String
}

/// Whether a value may be sealed for a machine behind a hub. Everything else keeps the "Trust hub and unlock" lock.
struct SecretSealingRule {
    enum Decision {
        case sealed(SealedMachine, SealedAnswerTicket)
        /// The offer did not pass the check against the pin.
        case offerRefused
        case trustHub(SecretPrivateWay?)
    }

    /// The wire id of the machine, which is its environment id.
    let targetID: String
    let hubID: String
    /// The paired record with exactly this environment id. Aliases and node ids are not looked up.
    let record: (String) -> PersistedPairedMachineRecord?
    /// The pin of a Pen node id.
    let pin: (String) -> MachinePinEntry?
    let sealing: any SecretSealing
    /// The machine itself says that it takes the check with six digits, over a connection of its own.
    let takesCodeCheck: Bool
    let deviceID: String?

    func decide(offer: SecretOfferFacts?) -> Decision {
        guard targetID != hubID, let hub = record(hubID).flatMap(MachineKeys.init) else { return .trustHub(nil) }
        guard let saved = record(targetID) else { return .trustHub(.scan(environmentID: nil)) }
        // A record whose keys cannot be read can still be scanned again.
        guard let target = MachineKeys(saved) else { return .trustHub(.scan(environmentID: targetID)) }
        guard target.nodeID != hub.nodeID, target.noisePubB64 != hub.noisePubB64 else { return .trustHub(nil) }
        guard let pin = pin(target.nodeID), sealing.isValid(pin, target: target, hub: hub) else {
            return .trustHub(takesCodeCheck ? .checkCode(environmentID: targetID) : .scan(environmentID: targetID))
        }
        guard let offer else { return .trustHub(.setUp(hubID: hubID)) }
        guard let verified = try? sealing.verify(offer, pinnedNodeID: pin.nodeID) else { return .offerRefused }
        guard let deviceID, !deviceID.isEmpty else { return .trustHub(nil) }
        return .sealed(
            SealedMachine(name: pin.confirmedName, nodeID: pin.nodeID, hubID: hubID, hub: record(hubID)?.displayName, origin: offer.origin),
            SealedAnswerTicket(offer: verified, deviceID: deviceID)
        )
    }
}
