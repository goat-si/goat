import Foundation

/// Where Add Environment scrolls next. RN keeps the pairing card at the top of the page and scrolls back to it whenever
/// an attempt starts or fails (`revealPairingCardAtTop`, ConnectionsNewRouteScreen.tsx:336-350, which also dismisses
/// the keyboard), and scrolls down to the Advanced fields only for "Enter link manually"
/// (`scrollManualInputIntoView`, :352-354, :926-929).
public enum PairingScrollTarget: Sendable, Equatable {
    case pairingCard
    case manualInput
}

/// One scroll the page has not done yet. `serial` makes a repeated request to the same place a new value.
public struct PairingScrollRequest: Sendable, Equatable {
    public let target: PairingScrollTarget
    public let serial: Int

    static func next(_ target: PairingScrollTarget, after previous: PairingScrollRequest?) -> PairingScrollRequest {
        PairingScrollRequest(target: target, serial: (previous?.serial ?? 0) &+ 1)
    }
}
