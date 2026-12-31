import Foundation

/// The host's answer to `open_secret_intake`: how a value would travel from this phone.
struct SecretIntake: Sendable, Equatable {
    let route: SecretRouteTrust
    let allowsPhoneVaultSave: Bool
    let fileTtlSeconds: Int?
    /// The site the host would use the value on, when it names one.
    var origin: String?
    /// The offer as it came. Only the shared Rust code reads it.
    var offerJSON: String?
    /// The reply says that a machine in between passes a sealed answer on.
    var isSealedHop = false
    /// Saved items and the skip reason from this reply. Nil when the reply has no such field, and then the request's own count.
    var choices: [VaultChoiceItem]?
    var skip: SecretVaultSkipReason?
}

/// The request as this phone shows it. An offer has to name the same.
struct SecretRequestFacts: Sendable, Equatable {
    var kind = "secret"
    var delivery: String?
    var origin: String?
}

enum SecretIntakeReply: Sendable, Equatable {
    case intake(SecretIntake)
    /// A directly connected host that predates the call.
    case notReported
    /// A hub passes the value on, and nothing confirms that only the target can read it. `id` tells hubs of one name apart.
    /// `origin` is the site the reply named, if any.
    case hubUnconfirmed(hub: String?, id: String, origin: String? = nil)
    /// This phone checked the machine, and its offer passed. The hub cannot read the answer.
    case sealed(SealedMachine)
    /// The machine is checked, and the offer does not come from it or not for this request.
    case offerRefused
}

/// The exact connection a check used. Later calls go over this one or not at all.
struct SecretRoutePin: Sendable, Equatable {
    let environmentID: String
    let nodeID: String?
    let socketID: String?
}

struct SecretIntakeCheck: Sendable {
    var reply: SecretIntakeReply
    var pin: SecretRoutePin?
    /// The machine as this phone paired or checked it. A host can rename itself, so its own label proves nothing.
    var machineName: String?
    /// How the person can stop depending on the hub.
    var way: SecretPrivateWay?
    /// Only with a `sealed` reply.
    var ticket: SealedAnswerTicket?
    var choices: [VaultChoiceItem]?
    var skip: SecretVaultSkipReason?
    /// The saved cards that the machine offered over a direct connection. A hub would get the security code before the machine
    /// behind it refuses the answer.
    var cards = SavedCards()
}

/// The saved cards that a person can tell apart by name, for one site.
struct SavedCards: Sendable, Equatable {
    /// The longest name the vault of a computer takes.
    static let maxNameLength = 128
    var items: [VaultChoiceItem] = []
    /// Some offered cards look the same, so they are left out and have to be typed.
    var lookAlike = false

    init() {}

    init(_ choices: [VaultChoiceItem]?, origin: String?) {
        guard let site = SecretVaultDetails.canonicalOrigin(origin) else { return }
        let offered = (choices ?? []).filter { $0.provider == VaultChoiceItem.localVault && SecretVaultDetails.canonicalOrigin($0.origin) == site }
        let looks = Dictionary(grouping: offered) { Self.look($0.name) }
        items = offered.filter { card in
            let look = Self.look(card.name)
            return card.name.utf16.count <= Self.maxNameLength && !look.isEmpty && looks[look]?.count == 1
        }
        lookAlike = items.count < offered.count
    }

    private static func look(_ name: String) -> String {
        // The blank braille pattern draws nothing, but Unicode does not count it as ignorable.
        let drawn = name.unicodeScalars.filter { !$0.properties.isDefaultIgnorableCodePoint && $0 != "\u{2800}" }
        return String(String.UnicodeScalarView(drawn)).precomposedStringWithCompatibilityMapping.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }
}

/// Which machines report connections (`host_status.secretIntake`). A machine that did once must keep doing so:
/// if the report disappears, something in between may be hiding it.
final class SecretIntakeCapability: @unchecked Sendable {
    static let shared = SecretIntakeCapability()
    static let storageKey = "goat.secretIntake.machines"

    private let lock = NSLock()
    private let defaults: UserDefaults
    private var advertised: [String: Bool] = [:]
    private var codeChecks: Set<String> = []
    private var providerSettings: Set<String> = []

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    /// Reads one `host_status` frame. Other frames are ignored.
    func record(_ root: [String: Any], environmentID: String) {
        guard root["type"] as? String == "host_status" else { return }
        let supported = (root["secretIntake"] as? Bool) == true
        lock.withLock {
            advertised[environmentID] = supported
            Self.set(&codeChecks, environmentID, (root["machineCheck"] as? Bool) == true)
            Self.set(&providerSettings, environmentID, (root["secretProviders"] as? Bool) == true)
        }
        if supported { remember(environmentID) }
    }

    /// The machine takes the check with six digits from its phones.
    func takesCodeCheck(_ environmentID: String) -> Bool { lock.withLock { codeChecks.contains(environmentID) } }
    /// The machine takes changes to 1Password accounts, also for the machines behind it.
    func takesSecretProviders(_ environmentID: String) -> Bool { lock.withLock { providerSettings.contains(environmentID) } }

    private static func set(_ machines: inout Set<String>, _ id: String, _ isOn: Bool) {
        if isOn { machines.insert(id) } else { machines.remove(id) }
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
        if viaHub, intake.isSealedHop || intake.route.tier == .hubWebRelayed || intake.route.tier.tone == .neutral {
            return .hubUnconfirmed(hub: hub, id: hubID, origin: intake.origin)
        }
        return .intake(deliverable(intake, viaHub: viaHub))
    }

    /// Only an offer that passed the check makes a route sealed (`SecretSealingRule`). Without one the hub would read the value.
    /// `viaHub` comes from this phone's own connection. Behind a hub no report may claim a protected route.
    static func deliverable(_ intake: SecretIntake, viaHub: Bool = false) -> SecretIntake {
        guard intake.route.tier == .hubForwardedSealed || (viaHub && intake.route.tier.tone == .neutral) else { return intake }
        let route = SecretRouteTrust(tier: .unverified, targetMachine: intake.route.targetMachine, hubName: intake.route.hubName)
        return SecretIntake(route: route, allowsPhoneVaultSave: false, fileTtlSeconds: intake.fileTtlSeconds, origin: intake.origin)
    }
}
