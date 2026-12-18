package si.goat.mobile.features.diagnostics

import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.features.settings.M4CCutoverGateProvider
import si.goat.mobile.features.settings.M4CCutoverGateStatus
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

interface DiagnosticsService {
    suspend fun loadDiagnostics(): M4CResult<DiagnosticsBundleSnapshot>
    suspend fun buildRedactedExport(): M4CResult<RedactedDiagnosticsExport>
    suspend fun clearVolatileCache(): M4CResult<DiagnosticsStorageBreakdown>
}

class UnconfiguredDiagnosticsService : DiagnosticsService {
    override suspend fun loadDiagnostics(): M4CResult<DiagnosticsBundleSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadDiagnostics"))

    override suspend fun buildRedactedExport(): M4CResult<RedactedDiagnosticsExport> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("buildRedactedExport"))

    override suspend fun clearVolatileCache(): M4CResult<DiagnosticsStorageBreakdown> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("clearVolatileCache"))
}

class CutoverGatedDiagnosticsService(
    private val underlying: DiagnosticsService,
    private val cutoverGate: M4CCutoverGateProvider,
) : DiagnosticsService {
    private suspend inline fun <T> guarded(
        operation: String,
        block: () -> M4CResult<T>,
    ): M4CResult<T> = when (val gate = cutoverGate.evaluate(operation)) {
        M4CCutoverGateStatus.Allowed -> block()
        is M4CCutoverGateStatus.Blocked -> M4CResult.Failure(M4CServiceError.CutoverBlocked(gate.reason))
    }

    override suspend fun loadDiagnostics(): M4CResult<DiagnosticsBundleSnapshot> =
        guarded("loading diagnostics") { underlying.loadDiagnostics() }

    override suspend fun buildRedactedExport(): M4CResult<RedactedDiagnosticsExport> =
        guarded("exporting diagnostics") { underlying.buildRedactedExport() }

    override suspend fun clearVolatileCache(): M4CResult<DiagnosticsStorageBreakdown> =
        guarded("clearing volatile cache") { underlying.clearVolatileCache() }
}

class PreviewDiagnosticsService(
    initialStorage: DiagnosticsStorageBreakdown = DiagnosticsStorageBreakdown(
        volatileRenderCacheBytes = 18L * 1024L * 1024L,
        volatileMediaThumbnailBytes = 9L * 1024L * 1024L,
        volatileOfflineThreadsBytes = 4L * 1024L * 1024L,
        durableMetadataCount = 14,
        pairedMachineCredentialsCount = 4,
        lastClearedLabel = "2d ago",
    ),
    private val isOffline: Boolean = false,
) : DiagnosticsService {
    private val lock = Any()
    private var storage: DiagnosticsStorageBreakdown = initialStorage

    @Volatile
    var forcedError: M4CServiceError? = null

    private val rawLogs: List<RawLogRow> = listOf(
        RawLogRow(
            id = "log-1",
            time = "03:18:04",
            subsystem = "transport",
            level = DiagnosticsHealthLevel.HEALTHY,
            raw = "Connected to mac-studio over Direct LAN (8ms) Authorization: Bearer secret_live_token_abc123456",
        ),
        RawLogRow(
            id = "log-2",
            time = "03:19:12",
            subsystem = "sqlite",
            level = DiagnosticsHealthLevel.HEALTHY,
            raw = "WAL quiesce cycle #12 verified 0 open handles; session=raw_cookie_xyz987",
        ),
        RawLogRow(
            id = "log-3",
            time = "03:20:45",
            subsystem = "relay",
            level = DiagnosticsHealthLevel.DEGRADED,
            raw = "Fallback probe https://relay.goat.si/ws?token=super_secret_query_token completed in 86ms",
        ),
    )

    override suspend fun loadDiagnostics(): M4CResult<DiagnosticsBundleSnapshot> {
        forcedError?.let { return M4CResult.Failure(it) }
        val snap = synchronized(lock) {
            val entries = rawLogs.map { row ->
                DiagnosticsLogEntry.redacted(
                    id = row.id,
                    timestampLabel = row.time,
                    subsystem = row.subsystem,
                    level = row.level,
                    rawMessage = row.raw,
                )
            }
            val runtime = DiagnosticsRuntimeInfo(
                appVersion = "2.0.0",
                buildNumber = "6448",
                flavorLabel = "GOAT 2 Native",
                penChannelLabel = "release",
                applicationId = "si.goat.goat2.native",
                activeRouteSummary = "Direct LAN · 8ms",
                sqliteSuspensionSummary = "WAL quiesced cleanly (0 leaks)",
            )
            DiagnosticsBundleSnapshot(
                runtime = runtime,
                connectionHealth = if (isOffline) DiagnosticsHealthLevel.CRITICAL else DiagnosticsHealthLevel.HEALTHY,
                activeRouteKind = ConnectionRouteKind.DIRECT_LAN,
                activeLatencyMillis = if (isOffline) null else 8,
                cutoverPhaseLabel = "Completed (Keystore Ready)",
                storage = storage,
                recentLogs = entries,
                generatedAtLabel = "2026-12-19 03:24 UTC",
                isOffline = isOffline,
            )
        }
        return M4CResult.Success(snap)
    }

    override suspend fun buildRedactedExport(): M4CResult<RedactedDiagnosticsExport> {
        return when (val loaded = loadDiagnostics()) {
            is M4CResult.Failure -> loaded
            is M4CResult.Success -> {
                val rawPayload = formatBundle(loaded.value)
                when (val safe = DiagnosticsRedactor.safeRedactedExport(rawPayload)) {
                    is M4CResult.Failure -> safe
                    is M4CResult.Success -> M4CResult.Success(
                        RedactedDiagnosticsExport(
                            filename = "goat2-diagnostics-redacted-${loaded.value.runtime.buildNumber}.txt",
                            payload = safe.value,
                        ),
                    )
                }
            }
        }
    }

    override suspend fun clearVolatileCache(): M4CResult<DiagnosticsStorageBreakdown> {
        forcedError?.let { return M4CResult.Failure(it) }
        val updated = synchronized(lock) {
            storage = storage.copy(
                volatileRenderCacheBytes = 0L,
                volatileMediaThumbnailBytes = 0L,
                volatileOfflineThreadsBytes = 0L,
                lastClearedLabel = "Just now",
            )
            storage
        }
        return M4CResult.Success(updated)
    }

    private data class RawLogRow(
        val id: String,
        val time: String,
        val subsystem: String,
        val level: DiagnosticsHealthLevel,
        val raw: String,
    )

    companion object {
        fun formatBundle(snapshot: DiagnosticsBundleSnapshot): String = buildString {
            appendLine("GOAT 2 Native Diagnostics Bundle (Redacted)")
            appendLine("generated_at: ${snapshot.generatedAtLabel}")
            appendLine("app_version: ${snapshot.runtime.appVersion} (${snapshot.runtime.buildNumber})")
            appendLine("flavor: ${snapshot.runtime.flavorLabel}")
            appendLine("application_id: ${snapshot.runtime.applicationId}")
            appendLine("pen_channel: ${snapshot.runtime.penChannelLabel}")
            appendLine("connection_health: ${snapshot.connectionHealth.label}")
            appendLine("active_route: ${snapshot.activeRouteKind.label}")
            appendLine("latency_ms: ${snapshot.activeLatencyMillis?.toString() ?: "offline"}")
            appendLine("cutover_phase: ${snapshot.cutoverPhaseLabel}")
            appendLine("sqlite_quiesce: ${snapshot.runtime.sqliteSuspensionSummary}")
            appendLine("volatile_cache_bytes: ${snapshot.storage.totalVolatileBytes}")
            appendLine("durable_metadata_count: ${snapshot.storage.durableMetadataCount}")
            appendLine("paired_credentials_count: ${snapshot.storage.pairedMachineCredentialsCount}")
            append("recent_logs:")
            snapshot.recentLogs.forEach { entry ->
                append("\n  [${entry.timestampLabel}] [${entry.subsystem}] [${entry.level.label}] ${entry.message}")
            }
        }
    }
}
