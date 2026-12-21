package si.goat.mobile.features.pairing.flow

/**
 * Result of mapping a raw Pen `not-paired` reason to user-facing copy.
 *
 * Ports `FormattedNotPairedReason` and `formatNotPairedReason` from
 * `apps/mobile/src/features/connection/pairingErrorCopy.ts` (Android branch: `isIos = false`).
 */
data class FormattedNotPairedReason(
    val message: String,
    val showLocalNetworkSettings: Boolean = false,
)

internal object PenNotPairedReasons {
    const val UNREACHABLE_SERVER = "could not reach the server for pairing"
    const val UNREACHABLE_TAILNET =
        "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake."
    const val UNREACHABLE_NETWORK =
        "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again."
    const val REFUSED_INVITE =
        "the machine refused this invite: it was used, expired or cancelled, or the machine runs a different GOAT channel (Dev or release) than this app"
    const val STREAM_CLOSED = "the pairing stream closed before the server answered"
    const val INTERRUPTED_PRE_202 = "interrupted before the server answered"
}

/**
 * Formats a `PenPairingView.NotPaired.reason` into calm Android user copy.
 * Matches RN `formatNotPairedReason(reason, { isIos: false, isOffline })`.
 */
fun formatNotPairedReason(
    reason: String,
    isOffline: Boolean = false,
): FormattedNotPairedReason {
    if (isOffline) {
        return FormattedNotPairedReason(
            message = "This phone is offline. Connect to Wi-Fi or cellular, then try again.",
            showLocalNetworkSettings = false,
        )
    }
    val message = when (reason) {
        PenNotPairedReasons.REFUSED_INVITE ->
            "The machine refused this invite. It may already be used, expired, or from a different GOAT channel (Dev vs release). Show a new QR code on GOAT Desktop."
        PenNotPairedReasons.UNREACHABLE_TAILNET ->
            "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake."
        PenNotPairedReasons.UNREACHABLE_NETWORK ->
            "Can't reach this machine. Check the phone is on the same network as the machine, the machine is awake, or turn on Tailscale on both and pair again."
        PenNotPairedReasons.UNREACHABLE_SERVER ->
            "Could not reach the machine for pairing. Check that your phone is online and GOAT Desktop is awake, then try again."
        PenNotPairedReasons.STREAM_CLOSED,
        PenNotPairedReasons.INTERRUPTED_PRE_202,
        ->
            "Connection dropped before the machine answered. If your network switched, try scanning or pasting again."
        else -> reason
    }
    return FormattedNotPairedReason(
        message = message,
        showLocalNetworkSettings = false,
    )
}
