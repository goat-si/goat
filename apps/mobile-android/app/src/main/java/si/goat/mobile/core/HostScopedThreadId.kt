package si.goat.mobile.core

/**
 * Host-scoped thread identity preventing collisions when multiple paired machines expose identical
 * local thread IDs (for example `thr_1` on both `mbp-hub` and `linux-builder`).
 *
 * Wire format: `<environmentId>::<threadId>`. Unscoped legacy IDs are preserved gracefully when no
 * delimiter is present and resolve against the active host environment.
 */
data class HostScopedThreadId(
    val environmentId: String,
    val threadId: String,
) {
    val compositeId: String
        get() = if (environmentId.isBlank()) threadId else "$environmentId$DELIMITER$threadId"

    companion object {
        const val DELIMITER: String = "::"

        fun format(environmentId: String?, threadId: String): String {
            val env = environmentId?.trim().orEmpty()
            val tid = threadId.trim()
            if (env.isEmpty() || tid.contains(DELIMITER)) return tid
            return "$env$DELIMITER$tid"
        }

        fun parse(raw: String, defaultEnvironmentId: String = ""): HostScopedThreadId {
            val trimmed = raw.trim()
            val idx = trimmed.indexOf(DELIMITER)
            if (idx <= 0 || idx + DELIMITER.length >= trimmed.length) {
                return HostScopedThreadId(
                    environmentId = defaultEnvironmentId.trim(),
                    threadId = trimmed,
                )
            }
            return HostScopedThreadId(
                environmentId = trimmed.substring(0, idx).trim(),
                threadId = trimmed.substring(idx + DELIMITER.length).trim(),
            )
        }
    }
}
