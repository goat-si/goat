import Foundation

/// Every string Add Environment shows, verbatim from RN (pairingErrorCopy.ts, connectionsNewRouteHelpers.ts,
/// PairingViewCard.tsx, ConnectionsNewRouteScreen.tsx). Messages are fixed strings: a scanned or pasted
/// payload is never echoed.
public enum PairingCopy {
    static let pairingPath = "Settings › Machines › Devices that can connect › Pair a device"
    static let hubScanHint = "In GOAT Desktop, open \(pairingPath), then scan the QR code."

    public static func title(for intent: ConnectHubIntent) -> String {
        switch intent {
        case .hub: return "Pair a machine"
        case .changeHub: return "Change machine"
        case .addServer: return "Pair another machine"
        case .addRoute: return "Add route"
        }
    }

    public static func scanHint(for intent: ConnectHubIntent) -> String {
        switch intent {
        case .hub, .addServer:
            return hubScanHint
        case .changeHub:
            return "\(hubScanHint) Your current machine is removed from this phone after the new one connects."
        case .addRoute:
            return "Scan the code from goat pair or open \(pairingPath) in GOAT Desktop and scan the QR code."
        }
    }

    public static let cameraOnlyOnTap = "Camera access is only requested when you tap the scanner to read a pairing QR code."
    public static let tailscaleNote = "To pair over Tailscale, turn on Tailscale on both this phone and the machine, signed in to the same tailnet."
    public static let noAccountNote = "Without an account, this phone gets alerts only while GOAT is open on it."
    public static let cameraAlertTitle = "Camera access needed"
    public static let cameraAlertMessage = "Camera access was denied for this app. Open Settings to enable it."
    public static let phoneOffline = "This phone is offline. Reconnect to Wi-Fi or cellular to finish pairing."
    public static let clipboardNotPasted = "GOAT could not read a link from the clipboard. If iOS asks, choose Allow Paste, or paste the link under Advanced."
    public static let clipboardFailed = "Could not read the clipboard. Paste the link manually under Advanced."
    public static let pairFailedFallback = "Failed to pair with the environment."
    public static let hubSaveFailed = "Couldn't save the new hub."
    public static let clientNotSupported = "Client not supported"

    public static func hubRemovalFailed(_ hub: String) -> String {
        "Connected to the new hub, but couldn't remove \(hub). Remove it from Environments."
    }

    // pairingErrorCopy.ts:5-17
    public static func channelMismatch(_ mismatch: PenChannelMismatch) -> String {
        if mismatch.scannedChannel == .dev {
            return "This pairing code is for GOAT 2 Dev, not GOAT 2. Open GOAT 2 on your computer, or scan with GOAT 2 Dev on this phone."
        }
        return "This pairing code is for GOAT 2, not GOAT 2 Dev. Open GOAT 2 Dev on your computer, or scan with GOAT 2 on this phone."
    }

    // pairingErrorCopy.ts:19-55; nil for inputs that are not rejected.
    public static func rejectedInput(_ input: ClassifiedPairingInput) -> String? {
        switch input {
        case .empty:
            return "Clipboard is empty. Copy a pairing link from GOAT Desktop first."
        case .sasCode:
            return "That looks like a 6-digit verification code. Scan the QR code or paste the pairing link first. The 6-digit code appears after connecting."
        case .unrecognized(.approvalQR):
            return approvalInvalid
        case .unrecognized(.missingPenParam):
            return "This GOAT pairing link is incomplete. Copy the full link or show a new QR code on GOAT Desktop."
        case .unrecognized(.nonPairingURL):
            return "This link is not a GOAT pairing link. Open \(pairingPath) on GOAT Desktop."
        case .unrecognized(.notGoatQR):
            return "Not a GOAT pairing code. Open \(pairingPath) on GOAT Desktop."
        case .hubLink:
            return hubLinkUnsupported()
        case .penLink:
            return nil
        }
    }

    // pairingErrorCopy.ts:33-38
    public static func approvalExpired(_ target: PairingApprovalScan.Target) -> String {
        switch target {
        case .web: return "This temporary web login QR code expired. Request a new QR code in the browser and scan again."
        case .mesh: return "This device approval QR code expired. Refresh the QR code on the new computer and scan again."
        }
    }

    public static let approvalInvalid = "This approval QR code is invalid or was rejected for security reasons. Show a fresh QR code and scan again."

    // pairingErrorCopy.ts:57-85
    public static func penError(_ failure: PenPairingFailure) -> String {
        switch failure {
        case .busy:
            return "Another pairing attempt is already in progress. Try again in a moment."
        case .decode(.expired):
            return "This pairing code expired. Show a new QR code on GOAT Desktop and try again."
        case .decode(.relayNotAllowed):
            return "This build cannot use the relay in that QR code. Make sure GOAT Desktop and this app are on the same channel and up to date."
        case .decode(.version):
            return "This QR code requires a newer version of GOAT Mobile. Update the app and scan again."
        case .decode(.link), .decode(.corrupt):
            return "This pairing code looks damaged or incomplete. Show a new QR code and scan again."
        case .relayListMissing:
            return "This build is missing its Pen relay list. Reinstall or update GOAT Mobile."
        case .message(let text):
            return text
        }
    }

    public struct NotPaired: Sendable, Equatable {
        public let message: String
        public let showLocalNetworkSettings: Bool
    }

    /// `reason` is a `PairingFailureReason`, or one of the sentences of pairingErrorCopy.ts:87-165 (iOS).
    public static func notPaired(reason: String, isOffline: Bool, locale: Locale? = nil) -> NotPaired {
        if isOffline {
            return NotPaired(message: PairingFailureReason.phoneOffline.message(locale: locale), showLocalNetworkSettings: false)
        }
        if let known = PairingFailureReason(rawValue: reason) {
            return NotPaired(message: known.message(locale: locale), showLocalNetworkSettings: known.suggestsLocalNetworkSettings)
        }
        switch reason {
        case "the machine refused this invite: it was used, expired or cancelled, or the machine runs a different GOAT channel (Dev or release) than this app":
            return NotPaired(message: "The machine refused this invite. It may already be used, expired, or from a different GOAT channel (Dev vs release). Show a new QR code on GOAT Desktop.", showLocalNetworkSettings: false)
        case "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.":
            return NotPaired(message: reason, showLocalNetworkSettings: false)
        case "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.":
            return NotPaired(message: "Can't reach this machine on your local network. Check that both devices are on the same network, the machine is awake, and Local Network access is enabled for GOAT in iOS Settings.", showLocalNetworkSettings: true)
        case "could not reach the server for pairing":
            return NotPaired(message: "Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again.", showLocalNetworkSettings: false)
        case "the pairing stream closed before the server answered", "interrupted before the server answered":
            return NotPaired(message: "Connection dropped before the machine answered. If your network switched, try scanning or pasting again.", showLocalNetworkSettings: false)
        default:
            return NotPaired(message: reason, showLocalNetworkSettings: false)
        }
    }

    // PairingViewCard.tsx:45-58. The host sends one of these four words. Anything else gets the general advice.
    public static func refusal(_ reason: String, locale: Locale? = nil) -> String {
        switch reason {
        case "mismatch": text("pairing_refused_mismatch", "Verification codes did not match.", locale)
        case "declined", "denied", "rejected": text("pairing_refused_declined", "Pairing was declined on the machine.", locale)
        case "expired": text("pairing_refused_expired", "This pairing code expired. Show a new QR on your machine.", locale)
        case "full": text("pairing_refused_full", "This machine already has the maximum number of paired phones.", locale)
        default: PairingFailureReason.hostRejected.message(locale: locale)
        }
    }

    private static func text(_ key: String, _ english: String, _ locale: Locale?) -> String {
        GoatL10n.string(forKey: key, defaultValue: english, locale: locale)
    }

    static func refusedTitle(locale: Locale? = nil) -> String { text("pairing_refused_title", "Pairing refused", locale) }
    static func notPairedTitle(locale: Locale? = nil) -> String { text("pairing_not_paired_title", "Not paired", locale) }
    static func failedTitle(locale: Locale? = nil) -> String { text("pairing_failed_title", "Pairing failed", locale) }
    static func scanAgain(locale: Locale? = nil) -> String { text("pairing_scan_again", "Scan again", locale) }

    /// A GOAT 1 hub's address and code, scanned or pasted. This app pairs GOAT 2 computers only.
    static func hubLinkUnsupported(locale: Locale? = nil) -> String {
        text("pairing_hub_link_unsupported", "This link is for a GOAT 1 hub, which this app can't pair. Show a pairing QR code in GOAT 2 on your computer and scan it.", locale)
    }

    static func incomingInvalid(_ problem: PairingFailureReason?, locale: Locale? = nil) -> String {
        problem?.message(locale: locale) ?? text("pairing_incoming_invalid", "Invalid pairing link. Scan the QR code again.", locale)
    }

    static func notificationsTitle(locale: Locale? = nil) -> String {
        text("pairing_notifications_title", "Get alerts on this phone", locale)
    }

    static func notificationsBody(locale: Locale? = nil) -> String {
        text("pairing_notifications_body", "Know when a task finishes or needs your answer.", locale)
    }

    static func notificationsEnable(locale: Locale? = nil) -> String {
        text("pairing_notifications_enable", "Turn on notifications", locale)
    }

    static func notificationsOff(locale: Locale? = nil) -> String {
        text("pairing_notifications_off", "Notifications are off for GOAT. Turn them on in iOS Settings.", locale)
    }

    // PairingViewCard.tsx:60-77
    public static func identityStatus(_ state: PenIdentityState) -> String? {
        switch state {
        case .identifying: return "Finishing machine setup…"
        case .completed: return "Ready to connect"
        case .pending: return "Paired. Will finish naming on next connection."
        case .refused: return "Machine refused this key. Scan the QR code again."
        case .idle: return nil
        }
    }

    /// "482913" -> "482 913" (PairingViewCard.tsx:79-85).
    public static func formatCode(_ code: String) -> String {
        let compact = code.filter { !$0.isWhitespace }
        guard compact.count == 6, compact.allSatisfy({ $0.isASCII && $0.isNumber }) else {
            return code.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return "\(compact.prefix(3)) \(compact.suffix(3))"
    }

    public static func codeConfirmHint(machine: String?) -> String {
        if let machine {
            return "Confirm this 6-digit code matches machine \(machine), then approve in GOAT Desktop."
        }
        return "Confirm this 6-digit code matches GOAT Desktop, then approve on your computer."
    }

    /// Paired machine subtitle (PairingViewCard.tsx:587-620).
    public static func pairedMachineSubtitle(_ machine: PenPairedMachine) -> String {
        if machine.refused { return "Removed on machine · scan QR to pair again" }
        if machine.environmentId == nil || machine.label == nil { return "Completing setup…" }
        let relay = machine.relayCount == 0 ? "Tailscale or same network" : machine.relayCount == 1 ? "1 relay" : "\(machine.relayCount) relays"
        return "Paired · \(relay)"
    }
}
