import Foundation

public enum PairingInputTab: String, CaseIterable, Identifiable, Sendable {
    case qrScan = "QR Code"
    case pairingLink = "Link"
    case manualCode = "Code"

    public var id: String { rawValue }
}

/// Full host pairing & connection recovery state machine.
public enum PairingSubmissionState: Sendable, Equatable {
    case idle
    case validating
    case submitting
    case reconnecting(machineName: String)
    case paired(MachineSummary)
    case offline(String)
    case authExpired(String)
    case failed(String)

    public var isBusy: Bool {
        switch self {
        case .validating, .submitting, .reconnecting:
            return true
        case .idle, .paired, .offline, .authExpired, .failed:
            return false
        }
    }
}

public struct PairingRoutePreview: Sendable, Equatable {
    public let routeKind: ConnectionRouteKind
    public let detailText: String

    public init(routeKind: ConnectionRouteKind, detailText: String) {
        self.routeKind = routeKind
        self.detailText = detailText
    }

    public static func infer(from rawInput: String) -> PairingRoutePreview {
        let lower = rawInput.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.contains("100.") || lower.contains("tailscale") || lower.contains(".ts.net") {
            return PairingRoutePreview(
                routeKind: .tailscaleDirect,
                detailText: "Direct encrypted peer route over Tailscale"
            )
        }
        if lower.contains("192.168.") || lower.contains("10.") || lower.contains(".local") || lower.contains(":47021") || lower.contains(":47022") {
            return PairingRoutePreview(
                routeKind: .directLAN,
                detailText: "Low-latency local network route"
            )
        }
        return PairingRoutePreview(
            routeKind: .penRelay,
            detailText: "End-to-end encrypted Pen 2 relay fallback"
        )
    }
}
