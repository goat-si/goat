import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The computer answered the pairing request with no: "mismatch", "declined", "expired" or "full".
struct PenPairingHostRefusal: Error, Equatable, LocalizedError {
    let reason: String
    var errorDescription: String? { PairingCopy.refusal(reason) }
}

/// Why a pairing did not finish, in words a person can act on. The raw value is the catalog key, and it is what
/// `PenPairingView.notPaired(reason:)` carries, so the card can show it in the phone's language.
enum PairingFailureReason: String, CaseIterable, Error, LocalizedError {
    case phoneOffline = "pairing_failure_phone_offline"
    case inviteRefused = "pairing_failure_invite_refused"
    case codeExpired = "pairing_refused_expired"
    case codeDamaged = "pairing_failure_code_damaged"
    case relayNotAllowed = "pairing_failure_relay_not_allowed"
    case appOutdated = "pairing_failure_app_outdated"
    case machineOffline = "pairing_failure_machine_offline"
    case tailscaleUnreachable = "pairing_failure_tailscale"
    case localNetworkUnreachable = "pairing_failure_local_network"
    case unreachable = "pairing_failure_unreachable"
    case relayRefused = "pairing_failure_relay_refused"
    case relayLimit = "pairing_failure_relay_limit"
    case dropped = "pairing_failure_dropped"
    case notApproved = "pairing_failure_not_approved"
    case tooManyRequests = "pairing_failure_too_many_requests"
    case hostRejected = "pairing_failure_host_rejected"
    case unknown = "pairing_failure_unknown"

    var errorDescription: String? { message() }

    /// iOS blocks local addresses until the person allows Local Network access.
    var suggestsLocalNetworkSettings: Bool { self == .localNetworkUnreachable }

    func message(locale: Locale? = nil) -> String {
        GoatL10n.string(forKey: rawValue, defaultValue: english, locale: locale)
    }

    private var english: String {
        switch self {
        case .phoneOffline: "This phone is offline. Connect to Wi-Fi or cellular, then try again."
        case .inviteRefused: "This code no longer works. It may be used or cancelled, or it is for another GOAT channel. Show a new QR code in GOAT on your computer and scan it."
        case .codeDamaged: "This pairing code looks damaged or incomplete. Show a new QR code and scan again."
        case .codeExpired: "This pairing code expired. Show a new QR on your machine."
        case .relayNotAllowed: "This app can't use the relay in that QR code. Check that GOAT on your computer and this app are on the same channel and up to date."
        case .appOutdated: "This QR code needs a newer version of GOAT on this phone. Update the app, then scan again."
        case .machineOffline: "Your computer isn't connected right now. Wake it, check that GOAT is running, then try again."
        case .tailscaleUnreachable: "Can't reach your computer over Tailscale. Turn on Tailscale on both devices, signed in to the same tailnet, then try again."
        case .localNetworkUnreachable: "Can't reach your computer on this network. Put both devices on the same network and allow Local Network access for GOAT in iOS Settings."
        case .unreachable: "Can't reach your computer. Check that it is awake and GOAT is running, then try again."
        case .relayRefused: "The relay didn't accept this connection. Update GOAT on both devices, then scan a new code."
        case .relayLimit: "This account has used its relay data for this month. Pair on the same network or over Tailscale."
        case .dropped: "The connection dropped before your computer answered. Try again."
        case .notApproved: "Nobody approved this phone in time. Show a new QR code and approve the phone on your computer."
        case .tooManyRequests: "Your computer has too many pairing requests open. Answer them there, then try again."
        case .hostRejected: "Your computer didn't accept the request. Update GOAT on both devices, then scan a new code."
        case .unknown: "Pairing didn't finish. Show a new QR code in GOAT on your computer, then try again."
        }
    }

    /// The reason behind an error of the pairing calls. Nil for an error that already reads as a sentence for people, like
    /// the note to unlock the phone first.
    static func classify(_ error: any Error, direct: [String], inviteVersion: UInt8? = nil) -> PairingFailureReason? {
        if let known = error as? PairingFailureReason { return known }
        switch error as? GoatCoreError {
        case .environmentOffline?: return .machineOffline
        case .authExpired?: return .inviteRefused
        case .invalidPairingInput(let text)?: return inviteReason(text, version: inviteVersion)
        case .transportBackpressure?: return .dropped
        case .rpcFailure(let message)?: return isTransportText(message) ? transportReason(message, direct: direct) : nil
        case .coreBindingNotAttached?, .mcpAppRefused?, .remoteOutdated?: return nil
        case nil: return transportReason(transportText(error), direct: direct)
        }
    }

    /// The newest invite format this app reads (`PairingLinkParser.decodePenQrBytes`, Rust `decode_pairing_qr`).
    private static let newestInviteVersion: UInt8 = 2

    /// The constant texts of `map_qr_error` in `link_parser.rs`. The core reports a newer format as an invalid payload, so the
    /// invite's own version byte tells the two apart.
    private static func inviteReason(_ text: String, version: UInt8?) -> PairingFailureReason {
        if let version, version > newestInviteVersion { return .appOutdated }
        if text.contains("expired") { return .codeExpired }
        if text.contains("allowlist") { return .relayNotAllowed }
        return .codeDamaged
    }

    /// The first byte of a `goat2://pair?pen=` payload.
    static func inviteVersion(in payload: String) -> UInt8? {
        guard let token = URLComponents(string: payload)?.queryItems?.first(where: { $0.name == "pen" })?.value else { return nil }
        return PairingLinkParser.decodeBase64URL(token)?.first
    }

    private static func transportText(_ error: any Error) -> String {
        #if canImport(GoatClientCore)
        if case let PenServiceError.Failed(code: code, detail: detail) = error { return "\(code): \(detail)" }
        #endif
        return (error as? any LocalizedError)?.errorDescription ?? String(describing: error)
    }

    private static func isTransportText(_ text: String) -> Bool {
        text.contains("ERR_PEN") || text.hasPrefix("pairing: ")
    }

    /// The constant texts of `pen_pairing_ffi_errors.rs` (`dial_failure`, `pair_request_failure`).
    private static func transportReason(_ text: String, direct: [String]) -> PairingFailureReason {
        func has(_ parts: String...) -> Bool { parts.contains { text.contains($0) } }
        if has("ERR_PEN_UNREGISTERED") { return .machineOffline }
        if has("ERR_PEN_REFUSED", "(4401)") { return .inviteRefused }
        if has("ERR_PEN_OVER_CAP", "(4430)") { return .relayLimit }
        if has("(4404)", "machine offline") { return .machineOffline }
        if has("(4403)") { return .relayRefused }
        if has("(4408)", "no direct path answered", "connection failed", "ERR_PEN_OPEN: timed out") { return unreachableReason(direct: direct) }
        if has("connection closed", "stream is closed", "stream failed", "pairing: timed out") { return .dropped }
        return .unknown
    }

    /// Which network to check: the invite names the computer's own addresses, when it has any.
    private static func unreachableReason(direct: [String]) -> PairingFailureReason {
        let hosts = direct.map(host(of:))
        if hosts.contains(where: TailnetHost.isPrivateLANIPv4) { return .localNetworkUnreachable }
        if hosts.contains(where: { TailnetHost.isTailnet($0) || TailnetHost.isSharedAddressSpace($0) }) { return .tailscaleUnreachable }
        return .unreachable
    }

    private static func host(of address: String) -> String {
        let trimmed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        return URLComponents(string: trimmed.contains("://") ? trimmed : "http://\(trimmed)")?.host ?? trimmed
    }
}
