import Foundation
import Observation

/// What is known about the connection a typed value would use.
enum SecretRouteState: Sendable, Equatable {
    case checking
    /// The host does not report connections yet. Input stays usable and the text claims nothing.
    case notReported
    /// A hub could read the value. The person may decide to trust it for this request.
    case hubUnconfirmed(hub: String?, trusted: Bool)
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
        case .hubUnconfirmed(_, let trusted): !trusted
        case .reported(let intake): [.unverified, .directUnpinnedSas].contains(intake.route.tier)
        }
    }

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
    private var answered: [String: (choice: String?, fileTtlSeconds: Int?)] = [:]
    @ObservationIgnored private var trustedHubs: Set<String> = []
    @ObservationIgnored private var generations: [String: Int] = [:]

    func state(_ key: String) -> SecretRouteState? { states[key] }

    /// "Trust hub and unlock", for this request only.
    func trustHub(_ key: String) {
        guard case .hubUnconfirmed(let hub, _)? = states[key] else { return }
        trustedHubs.insert(key)
        states[key] = .hubUnconfirmed(hub: hub, trusted: true)
    }

    /// What this phone knows about an answered request, for its receipt.
    func recordAnswer(_ requestID: String, choice: String?, fileTtlSeconds: Int?) { answered[requestID] = (choice, fileTtlSeconds) }

    /// What the timeline may say about a finished request. "Entered" needs the host's confirmation.
    func receipt(for card: ThreadSecretRequestCard, machine: String) -> SecretReceiptKind? {
        guard let label = card.resolutionLabel else { return nil }
        guard label == "Saved" else { return .skipped(label: card.label) }
        let known = answered[card.decisionID]
        if card.vault?.filled == true {
            if let name = known?.choice { return .vaultItemUsed(name: name, machine: machine) }
            if let origin = card.siteOrigin { return .entered(origin: origin) }
        }
        if card.delivery?.lowercased() == "file" { return .fileReadable(ttlSeconds: known?.fileTtlSeconds ?? card.vault?.fileTtlSeconds) }
        return .delivered(machine: machine, origin: card.siteOrigin)
    }

    /// `details` is the request's own report. It can only make the result stricter than the connection's.
    @discardableResult
    func check(
        _ key: String, details: SecretVaultDetails?, load: @MainActor () async throws -> SecretIntakeReply?
    ) async -> SecretRouteState {
        let generation = (generations[key] ?? 0) + 1
        generations[key] = generation
        if states[key] == nil || states[key] == .failed { states[key] = .checking }
        var next: SecretRouteState
        do {
            switch try await load() {
            case .intake(let intake): next = .reported(intake)
            case .hubUnconfirmed(let hub): next = .hubUnconfirmed(hub: hub, trusted: trustedHubs.contains(key))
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
        if case .reported(let intake) = next, (details?.origins ?? []).union(intake.origin.map { [$0] } ?? []).count > 1 {
            next = .originMismatch
        } else if (details?.origins.count ?? 0) > 1 {
            next = .originMismatch
        }
        // Only the newest check decides what the screen shows.
        if generations[key] == generation { states[key] = next }
        return next
    }

    func forget(_ key: String) {
        states[key] = nil
        generations[key] = nil
        trustedHubs.remove(key)
    }
}
