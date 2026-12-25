package si.goat.mobile.core.transport

internal object UnavailablePairingLinkParser {
    fun parse(): PairingParseResult = PairingParseResult.Invalid("Invalid or unsupported pairing link.")
}
