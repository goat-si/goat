package si.goat.mobile.features.diagnostics

import androidx.compose.runtime.Immutable
import java.util.Locale
import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.features.settings.M4CResult

enum class DiagnosticsHealthLevel(val label: String) {
    HEALTHY("Healthy"),
    DEGRADED("Degraded"),
    CRITICAL("Critical"),
}

@Immutable
data class DiagnosticsRuntimeInfo(
    val appVersion: String,
    val buildNumber: String,
    val flavorLabel: String,
    val penChannelLabel: String,
    val applicationId: String,
    val activeRouteSummary: String,
    val sqliteSuspensionSummary: String,
) {
    fun sanitized(): DiagnosticsRuntimeInfo = DiagnosticsRuntimeInfo(
        appVersion = DiagnosticsRedactor.redact(appVersion),
        buildNumber = DiagnosticsRedactor.redact(buildNumber),
        flavorLabel = DiagnosticsRedactor.redact(flavorLabel),
        penChannelLabel = DiagnosticsRedactor.redact(penChannelLabel),
        applicationId = DiagnosticsRedactor.redact(applicationId),
        activeRouteSummary = DiagnosticsRedactor.redact(activeRouteSummary),
        sqliteSuspensionSummary = DiagnosticsRedactor.redact(sqliteSuspensionSummary),
    )
}

@Immutable
data class DiagnosticsStorageBreakdown(
    val volatileRenderCacheBytes: Long,
    val volatileMediaThumbnailBytes: Long,
    val volatileOfflineThreadsBytes: Long,
    val durableMetadataCount: Int,
    val pairedMachineCredentialsCount: Int,
    val lastClearedLabel: String? = null,
) {
    val totalVolatileBytes: Long
        get() = volatileRenderCacheBytes + volatileMediaThumbnailBytes + volatileOfflineThreadsBytes

    val formattedTotalVolatile: String
        get() = formatBytes(totalVolatileBytes)

    fun sanitized(): DiagnosticsStorageBreakdown = copy(
        lastClearedLabel = lastClearedLabel?.let(DiagnosticsRedactor::redact),
    )

    companion object {
        fun formatBytes(bytes: Long): String {
            if (bytes <= 0L) return "0 B"
            val kb = bytes.toDouble() / 1024.0
            if (kb < 1024.0) {
                return String.format(Locale.US, "%.1f KB", kb)
            }
            val mb = kb / 1024.0
            return String.format(Locale.US, "%.1f MB", mb)
        }
    }
}

/**
 * Always-redacted diagnostics log entry; callers cannot instantiate or copy an unredacted entry.
 */
@Immutable
class DiagnosticsLogEntry private constructor(
    val id: String,
    val timestampLabel: String,
    val subsystem: String,
    val level: DiagnosticsHealthLevel,
    val message: String,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is DiagnosticsLogEntry) return false
        return id == other.id &&
            timestampLabel == other.timestampLabel &&
            subsystem == other.subsystem &&
            level == other.level &&
            message == other.message
    }

    override fun hashCode(): Int {
        var result = id.hashCode()
        result = 31 * result + timestampLabel.hashCode()
        result = 31 * result + subsystem.hashCode()
        result = 31 * result + level.hashCode()
        result = 31 * result + message.hashCode()
        return result
    }

    override fun toString(): String =
        "DiagnosticsLogEntry(timestampLabel=$timestampLabel, subsystem=$subsystem, level=$level, message=$message)"

    companion object {
        fun redacted(
            id: String,
            timestampLabel: String,
            subsystem: String,
            level: DiagnosticsHealthLevel,
            rawMessage: String,
        ): DiagnosticsLogEntry = DiagnosticsLogEntry(
            id = DiagnosticsRedactor.redact(id),
            timestampLabel = DiagnosticsRedactor.redact(timestampLabel),
            subsystem = DiagnosticsRedactor.redact(subsystem),
            level = level,
            message = DiagnosticsRedactor.redact(rawMessage),
        )
    }
}

@Immutable
data class DiagnosticsBundleSnapshot(
    val runtime: DiagnosticsRuntimeInfo,
    val connectionHealth: DiagnosticsHealthLevel,
    val activeRouteKind: ConnectionRouteKind,
    val activeLatencyMillis: Int?,
    val cutoverPhaseLabel: String,
    val storage: DiagnosticsStorageBreakdown,
    val recentLogs: List<DiagnosticsLogEntry>,
    val generatedAtLabel: String,
    val isOffline: Boolean = false,
) {
    fun sanitized(): DiagnosticsBundleSnapshot = copy(
        runtime = runtime.sanitized(),
        cutoverPhaseLabel = DiagnosticsRedactor.redact(cutoverPhaseLabel),
        storage = storage.sanitized(),
        recentLogs = recentLogs.map {
            DiagnosticsLogEntry.redacted(
                id = it.id,
                timestampLabel = it.timestampLabel,
                subsystem = it.subsystem,
                level = it.level,
                rawMessage = it.message,
            )
        }.toList(),
        generatedAtLabel = DiagnosticsRedactor.redact(generatedAtLabel),
    )
}

/**
 * Always-sanitized and always-redacted diagnostics export bundle.
 * Neither [filename] nor [payload] can ever hold unsanitized paths or raw credentials.
 */
@Immutable
class RedactedDiagnosticsExport private constructor(
    val filename: String,
    val payload: String,
) {
    val safeFilename: String
        get() = filename

    val lineCount: Int
        get() = payload.split('\n').size

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RedactedDiagnosticsExport) return false
        return filename == other.filename && payload == other.payload
    }

    override fun hashCode(): Int = 31 * filename.hashCode() + payload.hashCode()

    override fun toString(): String =
        "RedactedDiagnosticsExport(filename=$filename, lineCount=$lineCount)"

    companion object {
        operator fun invoke(
            filename: String,
            payload: String,
        ): RedactedDiagnosticsExport = RedactedDiagnosticsExport(
            filename = DiagnosticsRedactor.sanitizeFilename(filename),
            payload = DiagnosticsRedactor.redact(payload),
        )

        fun createVerified(
            filename: String,
            rawPayload: String,
        ): M4CResult<RedactedDiagnosticsExport> =
            when (val safe = DiagnosticsRedactor.safeRedactedExport(rawPayload)) {
                is M4CResult.Failure -> safe
                is M4CResult.Success -> M4CResult.Success(
                    RedactedDiagnosticsExport(
                        filename = DiagnosticsRedactor.sanitizeFilename(filename),
                        payload = safe.value,
                    ),
                )
            }
    }
}

@Immutable
sealed interface DiagnosticsLoadState {
    data object Idle : DiagnosticsLoadState
    data object Loading : DiagnosticsLoadState
    @Immutable
    data class Loaded(val snapshot: DiagnosticsBundleSnapshot) : DiagnosticsLoadState
    @Immutable
    data class Failed(val message: String) : DiagnosticsLoadState
}

@Immutable
sealed interface PendingDiagnosticsConfirmation {
    val title: String
    val message: String
    val confirmButtonTitle: String

    @Immutable
    data class ClearVolatileCache(
        val volatileFormattedSize: String,
        val preservedCredentialsCount: Int,
    ) : PendingDiagnosticsConfirmation {
        override val title: String = "Clear volatile cache?"
        override val message: String =
            "Deletes $volatileFormattedSize of render caches, thumbnails, and offline thread snapshots. Preserves $preservedCredentialsCount paired host credential(s) and durable metadata."
        override val confirmButtonTitle: String = "Clear Cache"
    }
}

@Immutable
data class DiagnosticsUiState(
    val loadState: DiagnosticsLoadState = DiagnosticsLoadState.Idle,
    val pendingConfirmation: PendingDiagnosticsConfirmation? = null,
    val lastExportedBundle: RedactedDiagnosticsExport? = null,
    val isPerformingAction: Boolean = false,
    val statusBannerMessage: String? = null,
    val actionErrorMessage: String? = null,
) {
    val snapshot: DiagnosticsBundleSnapshot?
        get() = (loadState as? DiagnosticsLoadState.Loaded)?.snapshot
}
