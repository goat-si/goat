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
    /// A hub passes the value on, and nothing confirms that only the target can read it.
    case hubUnconfirmed(hub: String?)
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
    func replyWithoutReport(machineIDs: [String], viaHub: Bool, hub: String?) -> SecretIntakeReply {
        if machineIDs.contains(where: isKnown) {
            return .intake(SecretIntake(route: SecretRouteTrust(tier: .unverified), allowsPhoneVaultSave: false, fileTtlSeconds: nil))
        }
        return viaHub ? .hubUnconfirmed(hub: hub) : .notReported
    }

    /// This build cannot seal a value for a machine behind a hub, so the hub would read it. The route may not claim otherwise.
    static func deliverable(_ intake: SecretIntake) -> SecretIntake {
        guard intake.route.tier == .hubForwardedSealed else { return intake }
        let route = SecretRouteTrust(tier: .unverified, targetMachine: intake.route.targetMachine, hubName: intake.route.hubName)
        return SecretIntake(route: route, allowsPhoneVaultSave: false, fileTtlSeconds: intake.fileTtlSeconds, origin: intake.origin)
    }
}
