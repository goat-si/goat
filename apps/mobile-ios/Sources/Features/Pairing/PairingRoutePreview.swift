import Foundation

/// Kept for the validator (`ValidatedQRPairingPayload.routePreview`): which route a pairing link names.
public struct PairingRoutePreview: Sendable, Equatable {
    public let routeKind: ConnectionRouteKind
    public let detailText: String

    public init(routeKind: ConnectionRouteKind, detailText: String) {
        self.routeKind = routeKind
        self.detailText = detailText
    }
}
