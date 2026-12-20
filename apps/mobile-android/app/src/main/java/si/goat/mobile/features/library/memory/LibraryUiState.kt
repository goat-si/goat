package si.goat.mobile.features.library.memory

import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.LibrarySectionId
import si.goat.mobile.core.models.LibrarySectionSummary
import si.goat.mobile.core.transport.PenChannel

data class LibraryUiState(
    val penChannel: PenChannel = PenChannel.RELEASE,
    val connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
    val librarySections: List<LibrarySectionSummary> = emptyList(),
    val selectedSection: LibrarySectionId? = null,
    val hosts: List<HostConnectionSummary> = emptyList(),
    val preferences: AppPreferences = AppPreferences(),
    val cacheSummary: ClientCacheSummary = ClientCacheSummary(),
    val cutoverState: CutoverMigrationState = CutoverMigrationState.Pending,
    val isPreviewDemoActive: Boolean = false,
    val confirmClearCacheVisible: Boolean = false,
    val feedbackMessage: String? = null,
) {
    val formattedVolatileCacheSize: String
        get() = formatByteSize(cacheSummary.volatileBytes)

    val cutoverStatusLabel: String
        get() = when (val state = cutoverState) {
            CutoverMigrationState.Pending -> "Pending"
            CutoverMigrationState.Running -> "Migrating..."
            CutoverMigrationState.NoLegacyData -> "No legacy data"
            is CutoverMigrationState.Completed ->
                "Completed (${state.report.migratedKeys.size} migrated)"
            is CutoverMigrationState.Incomplete ->
                "Incomplete (${state.report.failures.size} failed)"
            is CutoverMigrationState.Failed ->
                "Failed (${state.errorCategory})"
        }

    val cutoverCanRetry: Boolean
        get() = when (val state = cutoverState) {
            is CutoverMigrationState.Incomplete -> state.retryable
            is CutoverMigrationState.Failed -> state.retryable
            else -> false
        }
}

internal fun formatByteSize(bytes: Long): String {
    if (bytes <= 0L) return "0 B"
    val kb = bytes / 1024.0
    if (kb < 1024.0) return String.format(java.util.Locale.US, "%.1f KB", kb)
    val mb = kb / 1024.0
    return String.format(java.util.Locale.US, "%.1f MB", mb)
}
