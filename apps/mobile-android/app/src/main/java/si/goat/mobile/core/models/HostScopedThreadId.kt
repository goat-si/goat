package si.goat.mobile.core.models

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
        get() = when {
            environmentId.isBlank() -> threadId
            // Preserve both wire IDs even when the host contains the separator. The old format
            // never used a leading separator for an ordinary host, and is retained unchanged.
            DELIMITER in environmentId || environmentId.endsWith(':') ->
                "::$" + environmentId.length + ":" + environmentId + threadId
            else -> "$environmentId$DELIMITER$threadId"
        }

    companion object {
        const val DELIMITER: String = "::"

        fun format(environmentId: String?, threadId: String): String {
            val env = environmentId?.trim().orEmpty()
            val tid = threadId.trim()
            if (env.isEmpty()) return tid
            return HostScopedThreadId(env, tid).compositeId
        }

        fun parse(raw: String, defaultEnvironmentId: String = ""): HostScopedThreadId {
            val trimmed = raw.trim()
            if (trimmed.startsWith("::$")) {
                val split = trimmed.indexOf(':', 3)
                val length = if (split > 3) trimmed.substring(3, split).toIntOrNull() else null
                if (length != null && length in 1 until (trimmed.length - split - 1)) {
                    val end = split + 1 + length
                    return HostScopedThreadId(trimmed.substring(split + 1, end), trimmed.substring(end))
                }
            }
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
