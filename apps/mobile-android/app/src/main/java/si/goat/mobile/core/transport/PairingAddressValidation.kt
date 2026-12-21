package si.goat.mobile.core.transport

/**
 * Pure validation helpers for host direct addresses and allowlisted relay URLs used by
 * [LiveGoatCoreClientPairing].
 */
internal object PairingAddressValidation {
    private val DIRECT_HOST_REGEX =
        Regex("^([A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*)(?::([0-9]{1,5}))?$")
    private val DIRECT_IPV6_REGEX =
        Regex("^\\[([0-9a-fA-F:]+)](?::([0-9]{1,5}))?$")

    fun validateDirectAddress(rawAddress: String): String? {
        val trimmed = rawAddress.trim()
        if (trimmed.isEmpty()) return "Enter an IP address or hostname."
        if (trimmed.any { it.isWhitespace() || it.isISOControl() || it == '\\' } || trimmed.contains("://")) {
            return "Enter an IP address or hostname without a scheme (for example 100.64.0.10 or studio.ts.net:47022)."
        }
        if (trimmed.any { it == '/' || it == '?' || it == '#' || it == '@' }) {
            return "Enter only a host or IP address with an optional :port."
        }
        val ipv6 = DIRECT_IPV6_REGEX.matchEntire(trimmed)
        if (ipv6 != null) {
            val portStr = ipv6.groupValues[2]
            if (portStr.isNotEmpty() && (portStr.toIntOrNull() ?: 0) !in 1..65535) {
                return "Port must be between 1 and 65535."
            }
            return null
        }
        val hostMatch = DIRECT_HOST_REGEX.matchEntire(trimmed)
            ?: return "Enter a valid host or IP address with an optional :port."
        val portStr = hostMatch.groupValues[2]
        if (portStr.isNotEmpty() && (portStr.toIntOrNull() ?: 0) !in 1..65535) {
            return "Port must be between 1 and 65535."
        }
        return null
    }

    fun validateHostUrl(
        rawUrl: String,
        compiledRelays: List<String>,
    ): LiveGoatCoreClientPairing.HostUrlValidation {
        val clean = rawUrl.trim()
        if (clean.isEmpty()) return LiveGoatCoreClientPairing.HostUrlValidation.LabelOnly
        if (clean.any { it.isWhitespace() || it.isISOControl() || it == '\\' }) {
            return LiveGoatCoreClientPairing.HostUrlValidation.Invalid("Enter a valid address or URL without spaces.")
        }
        if (clean.contains("://")) {
            val normalized = PairingLinkParser.normalizeRelayOrigin(clean)
                ?: return LiveGoatCoreClientPairing.HostUrlValidation.Invalid(
                    "Relay URL must be an allowlisted https:// or wss:// origin without credentials or path.",
                )
            val allowed = compiledRelays.mapNotNull(PairingLinkParser::normalizeRelayOrigin).toSet()
            if (normalized !in allowed) {
                return LiveGoatCoreClientPairing.HostUrlValidation.Invalid("Relay '$normalized' is not on the allowlist.")
            }
            return LiveGoatCoreClientPairing.HostUrlValidation.AllowlistedRelay(normalized)
        }
        validateDirectAddress(clean)?.let { return LiveGoatCoreClientPairing.HostUrlValidation.Invalid(it) }
        return LiveGoatCoreClientPairing.HostUrlValidation.DirectAddress(clean)
    }
}
