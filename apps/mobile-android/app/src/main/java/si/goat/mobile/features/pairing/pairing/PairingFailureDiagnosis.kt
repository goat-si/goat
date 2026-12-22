package si.goat.mobile.features.pairing.pairing

import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PairingParseResult
import si.goat.mobile.core.transport.ParsedPairingPayload
import si.goat.mobile.features.settings.machines.DirectFailure
import si.goat.mobile.features.settings.machines.directFailureOf
import si.goat.mobile.features.settings.machines.isTailnetCandidate

internal const val PAIRING_EXPIRED_COPY = "This pairing code expired. Show a new QR code on GOAT Desktop and try again."
internal const val PAIRING_RELAY_NOT_ALLOWED_COPY =
    "This build cannot use the relay in that QR code. Make sure GOAT Desktop and this app are on the same channel and up to date."
internal const val PAIRING_DAMAGED_COPY = "This pairing code looks damaged or incomplete. Show a new QR code and scan again."
internal const val PAIRING_REFUSED_COPY =
    "The machine refused this invite. It may already be used, expired, or from a different GOAT channel (Dev vs release). Show a new QR code on GOAT Desktop."
internal const val PAIRING_TAILNET_UNREACHABLE_COPY =
    "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake."
internal const val PAIRING_NETWORK_UNREACHABLE_COPY =
    "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again."
internal const val PAIRING_GOAT_NOT_RUNNING_COPY = "GOAT is not running on that computer right now. Open it there, then try again."
internal const val PAIRING_RELAY_LIMIT_COPY = "The relay is limiting connections right now. Wait a minute, then try again."

private val BRIDGE_CODE = Regex("""ERR_[A-Z0-9_]{1,60}""")
private val UNREACHABLE = Regex("could not reach|unreachable|ERR_PEN_OPEN", RegexOption.IGNORE_CASE)
private val REFUSED = Regex("was refused|refused this invite", RegexOption.IGNORE_CASE)

/** Words for a link this phone could not read. The code comes from the Rust parser (link_parser.rs `link_codes`). */
internal fun pairingParseErrorCopy(result: PairingParseResult.Invalid): String = when (result.code) {
    "ERR_PAIRING_QR_EXPIRED" -> PAIRING_EXPIRED_COPY
    "ERR_PAIRING_QR_RELAY_NOT_ALLOWED" -> PAIRING_RELAY_NOT_ALLOWED_COPY
    "ERR_PAIRING_QR_INVALID", "ERR_PAIRING_MALFORMED_PEN", "ERR_PAIRING_MALFORMED_URL" -> PAIRING_DAMAGED_COPY
    else -> result.reason
}

/** Which of the three checks a failed pairing proves (packages/goat2-client/runtime/connection/pairingDiagnostics.ts). */
internal fun pairingFailedStep(message: String): PairingDiagnosticStepId? = when (directFailureOf(message)) {
    DirectFailure.NOT_LISTED, DirectFailure.NOT_ADMITTED -> PairingDiagnosticStepId.TOKEN
    DirectFailure.UNREGISTERED, DirectFailure.OVER_CAP, DirectFailure.BUSY -> PairingDiagnosticStepId.HUB
    DirectFailure.NODE_OFFLINE, DirectFailure.UNREACHABLE -> PairingDiagnosticStepId.NETWORK
    DirectFailure.OTHER, null -> when {
        message == PAIRING_GOAT_NOT_RUNNING_COPY -> PairingDiagnosticStepId.HUB
        REFUSED.containsMatchIn(message) -> PairingDiagnosticStepId.TOKEN
        UNREACHABLE.containsMatchIn(message) -> PairingDiagnosticStepId.NETWORK
        "incomplete pairing response" in message -> PairingDiagnosticStepId.HUB
        else -> null
    }
}

/** Null when the failure does not say which check failed, because three unchecked rows would explain nothing. */
internal fun diagnosePairingFailure(message: String, addresses: List<String>, hasRelays: Boolean, offline: Boolean): PairingDiagnosis? {
    val failed = if (offline) PairingDiagnosticStepId.NETWORK else pairingFailedStep(message) ?: return null
    return PairingDiagnosis(
        steps = PairingDiagnosticStepId.entries.map { step ->
            PairingDiagnosticStep(
                step,
                when {
                    step < failed -> PairingDiagnosticStepState.PASSED
                    step == failed -> PairingDiagnosticStepState.FAILED
                    else -> PairingDiagnosticStepState.UNCHECKED
                },
            )
        },
        failedStep = failed,
        offline = offline,
        // With a relay in the invite, Tailscale alone cannot be the reason.
        tailnet = !hasRelays && addresses.any(::isTailnetCandidate),
    )
}

/** A failed run with words a person can act on. The bridge's own text shows only when this phone does not know its code. */
internal fun explainPairingFailure(message: String, addresses: List<String>, hasRelays: Boolean, offline: Boolean): PenPairingOutcome.Failed {
    val diagnosis = diagnosePairingFailure(message, addresses, hasRelays, offline)
    // The pairing controller writes this one in English itself (PairingHostPersistence.sanitizePairingError).
    if (message.startsWith("Pairing link was refused or already used")) return PenPairingOutcome.Failed(PAIRING_REFUSED_COPY, diagnosis)
    if (!BRIDGE_CODE.containsMatchIn(message)) return PenPairingOutcome.Failed(message, diagnosis)
    val copy = when (directFailureOf(message)) {
        DirectFailure.UNREGISTERED -> PAIRING_GOAT_NOT_RUNNING_COPY
        DirectFailure.OVER_CAP, DirectFailure.BUSY -> PAIRING_RELAY_LIMIT_COPY
        else -> when (diagnosis?.failedStep) {
            PairingDiagnosticStepId.TOKEN -> PAIRING_REFUSED_COPY
            PairingDiagnosticStepId.NETWORK ->
                if (diagnosis.tailnet) PAIRING_TAILNET_UNREACHABLE_COPY else PAIRING_NETWORK_UNREACHABLE_COPY
            else -> message
        }
    }
    return PenPairingOutcome.Failed(copy, diagnosis)
}

/** The same for a run started from [payload], reading the addresses the invite carries. */
internal fun explainPairingFailure(message: String, payload: String, compiledRelays: List<String>, nowSeconds: Long, offline: Boolean): PenPairingOutcome.Failed =
    when (val parsed = PairingLinkParser.parse(payload, compiledRelays, nowSeconds)) {
        // The link itself was unreadable, so nothing was dialled and no check ran.
        is PairingParseResult.Invalid -> PenPairingOutcome.Failed(pairingParseErrorCopy(parsed), diagnosis = null)
        is PairingParseResult.Valid -> {
            val qr = (parsed.payload as? ParsedPairingPayload.PenQr)?.qr
            // The controller dials the build's own relays when the invite names neither a relay nor an address.
            explainPairingFailure(message, qr?.direct.orEmpty(), qr == null || qr.relays.isNotEmpty() || qr.direct.isEmpty(), offline)
        }
    }
