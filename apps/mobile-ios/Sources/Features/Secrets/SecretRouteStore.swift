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

    var tier: SecretRouteTrustTier? {
        if case .reported(let intake) = self { return intake.route.tier }
        return nil
    }

    var locksInput: Bool {
        switch self {
        case .checking, .failed, .originMismatch: true
        case .notReported: false
        case .hubUnconfirmed(_, _, let trusted): !trusted
        // Nothing is sealed yet, so "only the target can open it" is never true for a value this phone sends.
        case .reported(let intake): [.unverified, .directUnpinnedSas, .hubForwardedSealed].contains(intake.route.tier)
        }
    }

    /// Nobody between this phone and the machine can read the value, as far as the host reported.
    var isProtected: Bool { tier.map { $0.tone == .neutral && $0 != .hubForwardedSealed } ?? false }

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
    private struct Answer { let choice: String?, fileTtlSeconds: Int?, isProtected: Bool, machine: String? }
    private var answered: [String: Answer] = [:]
    @ObservationIgnored private var trustedHubs: Set<String> = []
    @ObservationIgnored private var generations: [String: Int] = [:]

    func state(_ key: String) -> SecretRouteState? { states[key] }

    /// The name from this phone's pairing record, once a check found a direct connection.
    func machineName(_ key: String) -> String? { machineNames[key] }
    func setMachineName(_ name: String?, for key: String) { if machineNames[key] != name { machineNames[key] = name } }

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
            if case .hubUnconfirmed = next { isBehindHub = true }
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
        generations[key] = nil
        trustedHubs = trustedHubs.filter { !$0.hasPrefix("\(key)\n") }
    }
}
