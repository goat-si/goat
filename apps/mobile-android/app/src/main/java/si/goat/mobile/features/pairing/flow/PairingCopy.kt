package si.goat.mobile.features.pairing.flow

import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.SavedEnvironment

/**
 * What the pairing page is for. Without an intent it only ever adds a computer: replacing one deletes the unsent work it has on this
 * phone, so that needs the explicit `change-hub` (RN chose it for every opening with a saved computer, connectHubIntent.ts:6-16).
 */
fun resolveConnectHubIntent(intent: String?, routeFor: String?, savedEnvironmentCount: Int): ConnectHubIntent {
    if (!routeFor.isNullOrEmpty()) return ConnectHubIntent.ADD_ROUTE
    ConnectHubIntent.entries.firstOrNull { it != ConnectHubIntent.ADD_ROUTE && it.wire == intent }?.let { return it }
    return if (savedEnvironmentCount == 0) ConnectHubIntent.HUB else ConnectHubIntent.ADD_SERVER
}

/** The computer in use, which "Change machine" replaces. Null when several are saved and none is known to be the one: no guess is made. */
fun selectHubEnvironmentId(environments: List<SavedEnvironment>, storedHubId: String?): String? =
    environments.firstOrNull { it.environmentId == storedHubId }?.environmentId ?: environments.singleOrNull()?.environmentId

/** RN `pairingScreenCopy` (connectionsNewRouteHelpers.ts:57-83). */
data class PairingScreenCopy(val title: String, val scanHint: String)

private const val HUB_SCAN_HINT =
    "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code."

fun pairingScreenCopy(intent: ConnectHubIntent): PairingScreenCopy = when (intent) {
    ConnectHubIntent.HUB -> PairingScreenCopy("Pair a machine", HUB_SCAN_HINT)
    // The page asks before the old machine goes (PairingDialog.RemoveOldHub), so the hint promises no removal.
    ConnectHubIntent.CHANGE_HUB -> PairingScreenCopy("Change machine", HUB_SCAN_HINT)
    ConnectHubIntent.ADD_SERVER -> PairingScreenCopy("Pair another machine", HUB_SCAN_HINT)
    ConnectHubIntent.ADD_ROUTE -> PairingScreenCopy(
        "Add route",
        "Scan the code from goat pair or open Settings › Machines › Devices that can connect › Pair a device in GOAT Desktop and scan the QR code.",
    )
}

/** RN `formatPenChannelMismatch` (pairingErrorCopy.ts). */
fun formatPenChannelMismatch(mismatch: PenChannelMismatch): String =
    if (mismatch.scanned == PenChannel.DEV) {
        "This pairing code is for GOAT 2 Dev, not GOAT2. Open GOAT2 on your computer, or scan with GOAT 2 Dev on this phone."
    } else {
        "This pairing code is for GOAT2, not GOAT 2 Dev. Open GOAT 2 Dev on your computer, or scan with GOAT2 on this phone."
    }

/** RN `formatRejectedPairingInput` (pairingErrorCopy.ts), for every input the page does not act on. */
fun formatRejectedPairingInput(classified: ClassifiedPairingInput): String = when (classified) {
    ClassifiedPairingInput.Empty -> "Clipboard is empty. Copy a pairing link from GOAT Desktop first."
    is ClassifiedPairingInput.SasCode ->
        "That looks like a 6-digit verification code. Scan the QR code or paste the pairing link first. The 6-digit code appears after connecting."
    is ClassifiedPairingInput.ApproveQrExpired -> if (classified.web) {
        "This temporary web login QR code expired. Request a new QR code in the browser and scan again."
    } else {
        "This device approval QR code expired. Refresh the QR code on the new computer and scan again."
    }
    ClassifiedPairingInput.ApproveQrInvalid, is ClassifiedPairingInput.ApprovalQr ->
        "This approval QR code is invalid or was rejected for security reasons. Show a fresh QR code and scan again."
    is ClassifiedPairingInput.Unrecognized -> when (classified.reason) {
        UnrecognizedReason.MISSING_PEN_PARAM ->
            "This GOAT pairing link is incomplete. Copy the full link or show a new QR code on GOAT Desktop."
        UnrecognizedReason.NON_PAIRING_URL ->
            "This link is not a GOAT pairing link. Open Settings › Machines › Devices that can connect › Pair a device on GOAT Desktop."
        UnrecognizedReason.NOT_GOAT_QR ->
            "Not a GOAT pairing code. Open Settings › Machines › Devices that can connect › Pair a device on GOAT Desktop."
    }
    is ClassifiedPairingInput.PenLink, is ClassifiedPairingInput.HubLink -> error("accepted input is not rejected")
}

/**
 * What a scanned approval QR does. 12G's approval sheet (#6537) implements it; the page reads it from
 * [LocalQrApprovalLauncher] and RN's `setQrApprovalRequest` becomes [open].
 */
fun interface QrApprovalLauncher {
    /** Opens the sheet for [raw], or says why the QR cannot be approved (RN `classifyApproveQrPayload`). */
    fun open(raw: String): QrApprovalLaunch
}

sealed interface QrApprovalLaunch {
    data object Opened : QrApprovalLaunch

    /** Not opened: the page shows [rejection]'s RN copy. */
    data class Rejected(val rejection: ClassifiedPairingInput) : QrApprovalLaunch
}

/** The QR approval sheet entry. Null until the sheet's lane provides it at the app root. */
val LocalQrApprovalLauncher = androidx.compose.runtime.staticCompositionLocalOf<QrApprovalLauncher?> { null }
