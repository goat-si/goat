package si.goat.mobile.core.ffi

/**
 * Pure-Kotlin normalization helpers shared between compile-time `DirectNativeClientMappers`
 * and unit tests (zero reflection, 100% R8-safe).
 */
internal object UniFFINativeClientParsers {

    fun normalizeRpcErrorCode(rawErrorCode: String?): Pair<Long?, String?> {
        val trimmed = rawErrorCode?.trim()?.takeIf { it.isNotEmpty() } ?: return null to null
        val numeric = trimmed.toLongOrNull()
        return numeric to (numeric?.toString() ?: trimmed)
    }

    fun buildQuiesceReport(
        openAfter: Int,
        activeTxAfter: Int,
        safe: Boolean,
    ): NativeQuiesceReport = NativeQuiesceReport(
        totalOpenConnectionsAfter = if (safe) openAfter else maxOf(1, openAfter),
        totalActiveTransactionsAfter = activeTxAfter,
        safeToSuspend = safe && openAfter == 0,
    )
}
