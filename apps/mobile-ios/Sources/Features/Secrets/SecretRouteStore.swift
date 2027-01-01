import Foundation
import Observation

/// What is known about the connection a typed value would use.
enum SecretRouteState: Sendable, Equatable {
    case checking
    /// The host does not report connections yet. Input stays usable and the text claims nothing.
    case notReported
    /// A hub could read the value. The person may decide to trust it for this request.
    case hubUnconfirmed(hub: String?, id: String, trusted: Bool)
    case reported(SecretIntake)
    /// The check itself failed, so nothing is known. This is not an older host.
    case failed
    /// The host named two different sites for one request.
    case originMismatch
    /// The hub passes the answer on and cannot read it. Only a checked machine with a checked offer gets here.
    case sealed(SealedMachine)
    /// The machine is checked, and what came through the hub does not match it.
    case offerRefused

    var tier: SecretRouteTrustTier? {
        if case .reported(let intake) = self { return intake.route.tier }
        return nil
    }

    var locksInput: Bool {
        switch self {
        case .checking, .failed, .originMismatch, .offerRefused: true
        case .notReported, .sealed: false
        case .hubUnconfirmed(_, _, let trusted): !trusted
        // A report alone never makes a route sealed. That takes the `sealed` state.
        case .reported(let intake): [.unverified, .directUnpinnedSas, .hubForwardedSealed].contains(intake.route.tier)
        }
    }

    var isSealed: Bool {
        if case .sealed = self { return true }
        return false
    }

    /// Nobody between this phone and the machine can read the value: checked here when sealed, reported by the host otherwise.
    var isProtected: Bool { isSealed || tier.map { $0.tone == .neutral && $0 != .hubForwardedSealed } == true }

    var allowsPhoneVaultSave: Bool {
        if case .reported(let intake) = self { return intake.allowsPhoneVaultSave }
        return false
    }
}

/// One check per open request.
@MainActor
@Observable
final class SecretRouteStore {
    static let shared = SecretRouteStore()

    private var states: [String: SecretRouteState] = [:]
    private var machineNames: [String: String] = [:]
    private var ways: [String: SecretPrivateWay] = [:]
    private var saved: [String: SavedItems] = [:]
    private var savedCards: [String: SavedCards] = [:]
    /// Hubs that already have this phone's key. For them a missing offer means an older machine.
    private var hubsWithKey: Set<String> = []
    private struct SavedItems: Equatable { let choices: [VaultChoiceItem]?, skip: SecretVaultSkipReason? }
    private struct Answer { let choice: String?, fileTtlSeconds: Int?, isProtected: Bool, machine: String? }
    private var answered: [String: Answer] = [:]
    @ObservationIgnored private var trustedHubs: Set<String> = []
    @ObservationIgnored private var generations: [String: Int] = [:]

    func state(_ key: String) -> SecretRouteState? { states[key] }

    /// The name from this phone's pairing record, once a check found a direct connection.
    func machineName(_ key: String) -> String? { machineNames[key] }
    func setMachineName(_ name: String?, for key: String) { if machineNames[key] != name { machineNames[key] = name } }

    /// How the person can stop depending on the hub. Nil when there is nothing to offer.
    func way(_ key: String) -> SecretPrivateWay? {
        if case .setUp(let hubID)? = ways[key], hubsWithKey.contains(hubID) { return nil }
        return ways[key]
    }
    func setWay(_ way: SecretPrivateWay?, for key: String) { if ways[key] != way { ways[key] = way } }
    func noteHubHasKey(_ hubID: String) { hubsWithKey.insert(hubID) }

    /// The request's vault fields with the saved items of the last check.
    func details(_ key: String, of details: SecretVaultDetails?) -> SecretVaultDetails? {
        guard let items = saved[key] else { return details }
        return (details ?? SecretVaultDetails()).replacingSaved(choices: items.choices, skip: items.skip)
    }
    func setSaved(choices: [VaultChoiceItem]?, skip: SecretVaultSkipReason?, for key: String) {
        let next = choices == nil && skip == nil ? nil : SavedItems(choices: choices, skip: skip)
        if saved[key] != next { saved[key] = next }
    }

    /// The saved cards of the last check. They exist only on a direct connection that the machine reported.
    func cards(_ key: String) -> SavedCards { savedCards[key] ?? SavedCards() }
    func generation(_ key: String) -> Int { generations[key] ?? 0 }
    /// Only the newest check decides, and none of a request that is gone.
    func setCards(_ cards: SavedCards, for key: String, generation: Int) {
        if self.generation(key) == generation, self.cards(key) != cards { savedCards[key] = cards }
    }

    /// "Trust hub and unlock", for this request and this hub only.
    func trustHub(_ key: String) {
        guard case .hubUnconfirmed(let hub, let id, _)? = states[key] else { return }
        trustedHubs.insert("\(key)\n\(id)")
        states[key] = .hubUnconfirmed(hub: hub, id: id, trusted: true)
    }

    /// What this phone knows about an answered request, for its receipt.
    func recordAnswer(_ requestID: String, choice: String?, fileTtlSeconds: Int?, isProtected: Bool = false, machine: String? = nil) {
        answered[requestID] = Answer(choice: choice, fileTtlSeconds: fileTtlSeconds, isProtected: isProtected, machine: machine)
    }

    /// What the timeline may say about a finished request. "Entered" needs the host's confirmation.
    func receipt(for card: ThreadSecretRequestCard, machine: String) -> SecretReceiptKind? {
        guard let label = card.resolutionLabel else { return nil }
        guard label == "Saved" else { return .skipped(label: card.label) }
        let known = answered[card.decisionID], machine = known?.machine ?? machine
        if card.vault?.filled == true {
            if let name = known?.choice { return .vaultItemUsed(name: name, machine: machine) }
            if let origin = card.siteOrigin { return .entered(origin: origin) }
        }
        if card.delivery?.lowercased() == "file" { return .fileReadable(ttlSeconds: known?.fileTtlSeconds ?? card.vault?.fileTtlSeconds) }
        return .delivered(machine: machine, origin: card.siteOrigin, isProtected: known?.isProtected ?? false)
    }

    /// `details` is the request's own report. It can only make the result stricter than the connection's.
    @discardableResult
    func check(
        _ key: String, details: SecretVaultDetails?, load: @MainActor () async throws -> SecretIntakeReply?
    ) async -> SecretRouteState {
        let generation = (generations[key] ?? 0) + 1
        generations[key] = generation
        if states[key] == nil || states[key] == .failed { states[key] = .checking }
        var next: SecretRouteState, offeredOrigin: String?
        do {
            switch try await load() {
            case .intake(let intake):
                next = .reported(intake)
                offeredOrigin = intake.origin
            case .hubUnconfirmed(let hub, let id, let origin):
                offeredOrigin = origin
                next = .hubUnconfirmed(hub: hub, id: id, trusted: trustedHubs.contains("\(key)\n\(id)"))
            case .sealed(let machine):
                offeredOrigin = machine.origin.flatMap(SecretVaultDetails.canonicalOrigin)
                next = .sealed(machine)
            case .offerRefused:
                next = .offerRefused
            case .notReported, nil:
                if let route = details?.route {
                    next = .reported(SecretIntakeCapability.deliverable(SecretIntake(
                        route: route, allowsPhoneVaultSave: false, fileTtlSeconds: details?.fileTtlSeconds
                    )))
                } else {
                    next = .notReported
                }
            }
        } catch {
            next = .failed
        }
        // The request's own report can only make this stricter. Behind a hub, "sealed" is what every report says, and the hub
        // lock already covers it.
        if let own = details?.route, next != .failed {
            var isBehindHub = false
            switch next {
            case .hubUnconfirmed, .sealed, .offerRefused: isBehindHub = true
            default: break
            }
            let locks = [.unverified, .directUnpinnedSas].contains(own.tier) || (own.tier == .hubForwardedSealed && !isBehindHub)
            if locks || (own.tier == .hubWebRelayed && !isBehindHub && !next.locksInput) {
                let strict = SecretIntake(route: own, allowsPhoneVaultSave: false, fileTtlSeconds: details?.fileTtlSeconds)
                next = .reported(SecretIntakeCapability.deliverable(strict))
            }
        }
        // The machine on the other end says that a machine in between can read the value. That needs a yes on any connection.
        if case .reported(let intake) = next, intake.route.tier == .hubWebRelayed {
            // The name it gives only tells two such reports apart. It is not shown.
            let id = "reported \(intake.route.hubName ?? "")"
            next = .hubUnconfirmed(hub: nil, id: id, trusted: trustedHubs.contains("\(key)\n\(id)"))
        }
        // Typed on a phone, a value always travels. "Only on this device" is not a claim this screen may repeat.
        if case .reported(let intake) = next, intake.route.tier == .local { next = .notReported }
        if (details?.origins ?? []).union(offeredOrigin.map { [$0] } ?? []).count > 1 { next = .originMismatch }
        // Only the newest check decides what the screen shows.
        if generations[key] == generation { states[key] = next }
        return next
    }

    func forget(_ key: String) {
        states[key] = nil
        machineNames[key] = nil
        ways[key] = nil
        saved[key] = nil
        savedCards[key] = nil
        generations[key] = nil
        trustedHubs = trustedHubs.filter { !$0.hasPrefix("\(key)\n") }
    }
}
