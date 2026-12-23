import Foundation

/// The host's answer to `open_secret_intake`: how a value would travel from this phone.
struct SecretIntake: Sendable, Equatable {
    let route: SecretRouteTrust
    let allowsPhoneVaultSave: Bool
    let fileTtlSeconds: Int?
    /// The site the host would use the value on, when it names one.
    var origin: String?
}

enum SecretIntakeReply: Sendable, Equatable {
    case intake(SecretIntake)
    /// A directly connected host that predates the call.
    case notReported
    /// A hub passes the value on, and nothing confirms that only the target can read it. `id` tells hubs of one name apart.
    /// `origin` is the site the reply named, if any.
    case hubUnconfirmed(hub: String?, id: String, origin: String? = nil)
}

/// The exact connection a check used. Later calls go over this one or not at all.
struct SecretRoutePin: Sendable, Equatable {
    let environmentID: String
    let nodeID: String?
    let socketID: String?
}

struct SecretIntakeCheck: Sendable {
    let reply: SecretIntakeReply
    var pin: SecretRoutePin?
    /// The directly connected machine as this phone paired it. A host can rename itself, so its own label proves nothing.
    var machineName: String?
}

/// Which machines report connections (`host_status.secretIntake`). A machine that did once must keep doing so:
/// if the report disappears, something in between may be hiding it.
final class SecretIntakeCapability: @unchecked Sendable {
    static let shared = SecretIntakeCapability()
    static let storageKey = "goat.secretIntake.machines"

    private let lock = NSLock()
    private let defaults: UserDefaults
    private var advertised: [String: Bool] = [:]

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    /// Reads one `host_status` frame. Other frames are ignored.
    func record(_ root: [String: Any], environmentID: String) {
        guard root["type"] as? String == "host_status" else { return }
        let supported = (root["secretIntake"] as? Bool) == true
        lock.withLock { advertised[environmentID] = supported }
        if supported { remember(environmentID) }
    }

    func isAdvertised(by environmentID: String) -> Bool { lock.withLock { advertised[environmentID] == true } }

    func remember(_ machine: String) {
        lock.withLock {
            var known = defaults.stringArray(forKey: Self.storageKey) ?? []
            guard !known.contains(machine) else { return }
            known.append(machine)
            defaults.set(known, forKey: Self.storageKey)
        }
    }

    func isKnown(_ machine: String) -> Bool { lock.withLock { (defaults.stringArray(forKey: Self.storageKey) ?? []).contains(machine) } }

    /// The decision without a report from the host.
    func replyWithoutReport(machineIDs: [String], viaHub: Bool, hub: String?, hubID: String) -> SecretIntakeReply {
        if machineIDs.contains(where: isKnown) {
            return .intake(SecretIntake(route: SecretRouteTrust(tier: .unverified), allowsPhoneVaultSave: false, fileTtlSeconds: nil))
        }
        return viaHub ? .hubUnconfirmed(hub: hub, id: hubID) : .notReported
    }

    /// The host's report as this phone may use it. Behind a hub the value goes as text the hub can read, whatever the report
    /// calls the route, because the report itself came through that hub. So it needs the person's trust in that hub.
    static func reply(_ intake: SecretIntake, viaHub: Bool, hub: String?, hubID: String) -> SecretIntakeReply {
        if viaHub, intake.route.tier == .hubWebRelayed || intake.route.tier.tone == .neutral {
            return .hubUnconfirmed(hub: hub, id: hubID, origin: intake.origin)
        }
        return .intake(deliverable(intake, viaHub: viaHub))
    }

    /// This build cannot seal a value for a machine behind a hub, so the hub would read it. `viaHub` comes from this phone's
    /// own connection. Behind a hub no report may claim a protected route, whatever it calls it.
    static func deliverable(_ intake: SecretIntake, viaHub: Bool = false) -> SecretIntake {
        guard intake.route.tier == .hubForwardedSealed || (viaHub && intake.route.tier.tone == .neutral) else { return intake }
        let route = SecretRouteTrust(tier: .unverified, targetMachine: intake.route.targetMachine, hubName: intake.route.hubName)
        return SecretIntake(route: route, allowsPhoneVaultSave: false, fileTtlSeconds: intake.fileTtlSeconds, origin: intake.origin)
    }
}
