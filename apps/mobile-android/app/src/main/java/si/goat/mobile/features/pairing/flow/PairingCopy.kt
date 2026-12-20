package si.goat.mobile.features.pairing.flow

import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.SavedEnvironment

/** RN `resolveConnectHubIntent` (connectHubIntent.ts:6-16). */
fun resolveConnectHubIntent(intent: String?, routeFor: String?, savedEnvironmentCount: Int): ConnectHubIntent {
    if (!routeFor.isNullOrEmpty()) return ConnectHubIntent.ADD_ROUTE
    ConnectHubIntent.entries.firstOrNull { it != ConnectHubIntent.ADD_ROUTE && it.wire == intent }?.let { return it }
    return if (savedEnvironmentCount == 0) ConnectHubIntent.HUB else ConnectHubIntent.CHANGE_HUB
}

/** RN `selectHubEnvironmentId` (connectHubIntent.ts:37-47). */
fun selectHubEnvironmentId(environments: List<SavedEnvironment>, storedHubId: String?): String? =
    environments.firstOrNull { it.environmentId == storedHubId }?.environmentId ?: environments.firstOrNull()?.environmentId

/** RN `pairingScreenCopy` (connectionsNewRouteHelpers.ts:57-83). */
data class PairingScreenCopy(val title: String, val scanHint: String)

private const val HUB_SCAN_HINT =
    "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code."

fun pairingScreenCopy(intent: ConnectHubIntent): PairingScreenCopy = when (intent) {
    ConnectHubIntent.HUB -> PairingScreenCopy("Pair a machine", HUB_SCAN_HINT)
    ConnectHubIntent.CHANGE_HUB -> PairingScreenCopy(
        "Change machine",
        "$HUB_SCAN_HINT Your current machine is removed from this phone after the new one connects.",
    )
    ConnectHubIntent.ADD_SERVER -> PairingScreenCopy("Pair another machine", HUB_SCAN_HINT)
    ConnectHubIntent.ADD_ROUTE -> PairingScreenCopy(
        "Add route",
        "Scan the code from goat pair or open Settings › Machines › Devices that can connect › Pair a device in GOAT Desktop and scan the QR code.",
    )
}

/** RN `useConnectHubEntryLabel`: the entry label of a pairing screen opened without an intent. */
fun connectHubEntryLabel(savedEnvironmentCount: Int): String =
    if (savedEnvironmentCount == 0) "Connect hub" else "Change hub"

/** RN `formatPenChannelMismatch` (pairingErrorCopy.ts). */
fun formatPenChannelMismatch(mismatch: PenChannelMismatch): String =
    if (mismatch.scanned == PenChannel.DEV) {
        "This pairing code is for GOAT 2 Dev, not GOAT 2. Open GOAT 2 on your computer, or scan with GOAT 2 Dev on this phone."
    } else {
        "This pairing code is for GOAT 2, not GOAT 2 Dev. Open GOAT 2 Dev on your computer, or scan with GOAT 2 on this phone."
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

/** RN copy of `handleSubmit` for an Address that is a GOAT 2 computer (ConnectionsNewRouteScreen.tsx:785-792). */
const val GOAT2_ADDRESS_COPY =
    "This looks like a GOAT 2 computer. Address and code are for GOAT 1 hubs. To pair GOAT 2, open Settings › Machines › Devices that can connect › Pair a device on the computer, then scan its QR code or paste its pairing link below."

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
