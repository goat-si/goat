import Foundation

/// Every string Add Environment shows, verbatim from RN (pairingErrorCopy.ts, connectionsNewRouteHelpers.ts,
/// PairingViewCard.tsx, ConnectionsNewRouteScreen.tsx). Messages are fixed strings: a scanned or pasted
/// payload is never echoed.
public enum PairingCopy {
    static var pairingPath: String { GoatL10n.sourceText("Settings › Machines › Devices that can connect › Pair a device") }
    static var hubScanHint: String { GoatL10n.sourceText("In GOAT Desktop, open \(pairingPath), then scan the QR code.") }

    /// "Another" only when this phone already has a computer.
    public static func title(for intent: ConnectHubIntent, hasMachines: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        switch intent {
        case .hub: return GoatL10n.sourceText("Pair a computer", locale: locale)
        case .changeHub: return MobileFeatureL10n.string(.machinesChangeMachine, locale: locale)
        case .addServer:
            return hasMachines
                ? GoatL10n.sourceText("Pair another computer", locale: locale) : GoatL10n.sourceText("Pair a computer", locale: locale)
        case .addRoute: return GoatL10n.sourceText("Add route", locale: locale)
        }
    }

    public static func scanHint(for intent: ConnectHubIntent) -> String {
        switch intent {
        case .hub, .addServer:
            return hubScanHint
        case .changeHub:
            return hubScanHint + " " + GoatL10n.sourceText("Your current machine is removed from this phone after the new one connects.")
        case .addRoute:
            return GoatL10n.sourceText("Scan the code from goat pair or open \(pairingPath) in GOAT Desktop and scan the QR code.")
        }
    }

    /// App Review 5.1.2(i): says before the first pairing where the words and files a person shares go.
    public static func aiProviderNote(locale: Locale? = nil) -> String {
        GoatL10n.sourceText("Prompts and files you share are sent to the AI provider set up on the paired computer.", locale: locale)
    }
    public static var cameraOnlyOnTap: String { GoatL10n.sourceText("Camera access is only requested when you tap the scanner to read a pairing QR code.") }
    public static var tailscaleNote: String { GoatL10n.sourceText("To pair over Tailscale, turn on Tailscale on both this phone and the machine, signed in to the same tailnet.") }
    public static var noAccountNote: String { GoatL10n.sourceText("Without an account, this phone gets alerts only while GOAT is open on it.") }
    public static var cameraAlertTitle: String { GoatL10n.sourceText("Camera access needed") }
    public static var cameraAlertMessage: String { GoatL10n.sourceText("Camera access was denied for this app. Open Settings to enable it.") }
    public static var phoneOffline: String { GoatL10n.sourceText("This phone is offline. Reconnect to Wi-Fi or cellular to finish pairing.") }
    public static var clipboardNotPasted: String { GoatL10n.sourceText("GOAT could not read a link from the clipboard. If iOS asks, choose Allow Paste, or paste the link under Advanced.") }
    public static var clipboardFailed: String { GoatL10n.sourceText("Could not read the clipboard. Paste the link manually under Advanced.") }
    public static var pairFailedFallback: String { GoatL10n.sourceText("Failed to pair with the environment.") }
    public static var hubSaveFailed: String { GoatL10n.sourceText("Couldn't save the new hub.") }
    public static var clientNotSupported: String { GoatL10n.sourceText("Client not supported") }

    public static func hubRemovalFailed(_ hub: String) -> String {
        GoatL10n.sourceText("Connected to the new hub, but couldn't remove \(hub). Remove it from Environments.")
    }

    // pairingErrorCopy.ts:5-17
    public static func channelMismatch(_ mismatch: PenChannelMismatch) -> String {
        if mismatch.scannedChannel == .dev {
            return GoatL10n.sourceText("This pairing code is for GOAT 2 Dev, not GOAT 2. Open GOAT 2 on your computer, or scan with GOAT 2 Dev on this phone.")
        }
        return GoatL10n.sourceText("This pairing code is for GOAT 2, not GOAT 2 Dev. Open GOAT 2 Dev on your computer, or scan with GOAT 2 on this phone.")
    }

    // pairingErrorCopy.ts:19-55; nil for inputs that are not rejected.
    public static func rejectedInput(_ input: ClassifiedPairingInput) -> String? {
        switch input {
        case .empty:
            return GoatL10n.sourceText("Clipboard is empty. Copy a pairing link from GOAT Desktop first.")
        case .sasCode:
            return GoatL10n.sourceText("That looks like a 6-digit verification code. Scan the QR code or paste the pairing link first. The 6-digit code appears after connecting.")
        case .unrecognized(.approvalQR):
            return approvalInvalid
        case .unrecognized(.missingPenParam):
            return GoatL10n.sourceText("This GOAT pairing link is incomplete. Copy the full link or show a new QR code on GOAT Desktop.")
        case .unrecognized(.nonPairingURL):
            return GoatL10n.sourceText("This link is not a GOAT pairing link. Open \(pairingPath) on GOAT Desktop.")
        case .unrecognized(.notGoatQR):
            return GoatL10n.sourceText("Not a GOAT pairing code. Open \(pairingPath) on GOAT Desktop.")
        case .hubLink:
            return hubLinkUnsupported()
        case .penLink:
            return nil
        }
    }

    // pairingErrorCopy.ts:33-38
    public static func approvalExpired(_ target: PairingApprovalScan.Target) -> String {
        switch target {
        case .web: return GoatL10n.sourceText("This temporary web login QR code expired. Request a new QR code in the browser and scan again.")
        case .mesh: return GoatL10n.sourceText("This device approval QR code expired. Refresh the QR code on the new computer and scan again.")
        }
    }

    public static var approvalInvalid: String { GoatL10n.sourceText("This approval QR code is invalid or was rejected for security reasons. Show a fresh QR code and scan again.") }

    // pairingErrorCopy.ts:57-85
    public static func penError(_ failure: PenPairingFailure) -> String {
        switch failure {
        case .busy:
            return GoatL10n.sourceText("Another pairing attempt is already in progress. Try again in a moment.")
        case .decode(.expired):
            return GoatL10n.sourceText("This pairing code expired. Show a new QR code on GOAT Desktop and try again.")
        case .decode(.relayNotAllowed):
            return GoatL10n.sourceText("This build cannot use the relay in that QR code. Make sure GOAT Desktop and this app are on the same channel and up to date.")
        case .decode(.version):
            return GoatL10n.sourceText("This QR code requires a newer version of GOAT Mobile. Update the app and scan again.")
        case .decode(.link), .decode(.corrupt):
            return GoatL10n.sourceText("This pairing code looks damaged or incomplete. Show a new QR code and scan again.")
        case .relayListMissing:
            return GoatL10n.sourceText("This build is missing its Pen relay list. Reinstall or update GOAT Mobile.")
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
            return NotPaired(message: GoatL10n.sourceText("The machine refused this invite. It may already be used, expired, or from a different GOAT channel (Dev vs release). Show a new QR code on GOAT Desktop.", locale: locale), showLocalNetworkSettings: false)
        case "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.":
            return NotPaired(message: GoatL10n.sourceText("Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.", locale: locale), showLocalNetworkSettings: false)
        case "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.":
            return NotPaired(message: GoatL10n.sourceText("Can't reach this machine on your local network. Check that both devices are on the same network, the machine is awake, and Local Network access is enabled for GOAT in iOS Settings.", locale: locale), showLocalNetworkSettings: true)
        case "could not reach the server for pairing":
            return NotPaired(message: GoatL10n.sourceText("Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again.", locale: locale), showLocalNetworkSettings: false)
        case "the pairing stream closed before the server answered", "interrupted before the server answered":
            return NotPaired(message: GoatL10n.sourceText("Connection dropped before the machine answered. If your network switched, try scanning or pasting again.", locale: locale), showLocalNetworkSettings: false)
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
        case .identifying: return GoatL10n.sourceText("Finishing machine setup…")
        case .completed: return GoatL10n.sourceText("Ready to connect")
        case .pending: return GoatL10n.sourceText("Paired. Will finish naming on next connection.")
        case .refused: return GoatL10n.sourceText("Machine refused this key. Scan the QR code again.")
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
            return GoatL10n.sourceText("Confirm this 6-digit code matches machine \(machine), then approve in GOAT Desktop.")
        }
        return GoatL10n.sourceText("Confirm this 6-digit code matches GOAT Desktop, then approve on your computer.")
    }

    /// Paired machine subtitle (PairingViewCard.tsx:587-620).
    public static func pairedMachineSubtitle(_ machine: PenPairedMachine) -> String {
        if machine.refused { return GoatL10n.sourceText("Removed on machine · scan QR to pair again") }
        if machine.environmentId == nil || machine.label == nil { return GoatL10n.sourceText("Completing setup…") }
        let relay = machine.relayCount == 0 ? GoatL10n.sourceText("Tailscale or same network") : machine.relayCount == 1 ? GoatL10n.sourceText("1 relay") : GoatL10n.sourceText("\(machine.relayCount) relays")
        return GoatL10n.sourceText("Paired · \(relay)")
    }
}
