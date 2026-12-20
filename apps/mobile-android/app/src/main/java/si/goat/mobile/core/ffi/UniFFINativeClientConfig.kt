package si.goat.mobile.core.ffi

import android.os.Build
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.enumConstant
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.hasProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.hasWritableProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeInstance
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeStatic
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.loadClassOrNull
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readLong
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readProperty
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.requireClass
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.writeProperty
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import java.io.File

/**
 * Authoritative hot-shell card summary returned by Rust `NativeClientHandle::shell_cards_summary` (`RS-1`).
 */
data class NativeShellSummaryRecord(
    val totalCards: Long = 0L,
    val ownedCards: Long = 0L,
    val unreadTotal: Long = 0L,
    val archivedCards: Long = 0L,
    val totalRunning: Long = 0L,
    val totalNeedsYou: Long = 0L,
    val machines: Map<String, ThreadsShellMachineCounts> = emptyMap(),
)

/**
 * Configuration, availability diagnostics, and RS-1 shell-summary aggregation helpers backing
 * [UniFFINativeClientBridge].
 */
internal object UniFFINativeClientConfig {
    private const val PKG: String = UniFFINativeClientBridge.PKG
    private const val TOP_LEVEL_CLASS: String = "$PKG.Goat_client_coreKt"
    private const val HANDLE_CLASS: String = "$PKG.NativeClientHandle"
    private const val PAIRING_SERVICE_CLASS: String = "$PKG.PenPairingService"

    private data class StatusCounts(
        val archived: Long = 0L,
        val running: Long = 0L,
        val needsYou: Long = 0L,
    )

    fun resolveFfiClassName(ffiPackage: String, simpleName: String): String =
        if (ffiPackage.endsWith("$")) "$ffiPackage$simpleName" else "$ffiPackage.$simpleName"

    fun defaultDirectHintsPath(
        conversationsDbPath: String,
        shellStorePath: String? = null,
        cacheDir: File? = null,
    ): String {
        val baseDir = cacheDir
            ?: shellStorePath?.let { File(it).parentFile }
            ?: File(conversationsDbPath).parentFile
        return if (baseDir != null) {
            File(baseDir, UniFFINativeClientBridge.DIRECT_HINTS_FILENAME).absolutePath
        } else {
            UniFFINativeClientBridge.DIRECT_HINTS_FILENAME
        }
    }

    fun isAvailable(): Boolean {
        if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) return false
        return loadClassOrNull(HANDLE_CLASS) != null && loadClassOrNull(TOP_LEVEL_CLASS) != null
    }

    fun availabilityDiagnostic(): String {
        if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) return "robolectric_jvm_fingerprint"
        val missing = buildList {
            if (loadClassOrNull(HANDLE_CLASS) == null) add(HANDLE_CLASS)
            if (loadClassOrNull(TOP_LEVEL_CLASS) == null) add(TOP_LEVEL_CLASS)
        }
        return if (missing.isEmpty()) "available" else "missing_classes=${missing.joinToString(",")}"
    }

    fun buildShellSummary(handle: Any, shellCache: () -> Any, ffiPackage: String): NativeShellSummaryRecord? = runCatching {
        val raw = invokeInstance(handle, "shellCardsSummary") ?: return null
        val total = readLong(raw, "total")
        val owned = readLong(raw, "ownedTotal")
        val unread = readLong(raw, "unreadTotal")
        val globalStatus = aggregateStatusBuckets(readProperty(raw, "byStatus") as? List<*>)
        val envBuckets = (readProperty(raw, "byEnvironment") as? List<*>).orEmpty().filterNotNull()
        val machines = LinkedHashMap<String, ThreadsShellMachineCounts>(envBuckets.size)
        if (envBuckets.size == 1) {
            val envId = readString(envBuckets[0], "key")
            if (envId.isNotBlank()) {
                machines[envId] = toMachineCounts(envId, readLong(envBuckets[0], "count"), globalStatus)
            }
        } else if (envBuckets.size > 1) {
            val cache = shellCache()
            val readClass = enumConstant(resolveFfiClassName(ffiPackage, "CacheReadClass"), "REQUIRED")
            val filterClass = requireClass(resolveFfiClassName(ffiPackage, "FfiShellCardCountFilter"))
            for (bucket in envBuckets) {
                val envId = readString(bucket, "key")
                if (envId.isBlank()) continue
                val generation = UniFFIReflectionSupport.toLongOrNull(invokeInstance(cache, "generation")) ?: 0L
                val filter = constructRecord(filterClass, envId, null, false)
                val envCounts = invokeInstance(cache, "cardsCounts", generation, readClass, filter) ?: return null
                val envStatus = aggregateStatusBuckets(readProperty(envCounts, "byStatus") as? List<*>)
                machines[envId] = toMachineCounts(envId, readLong(bucket, "count"), envStatus)
            }
        }
        NativeShellSummaryRecord(
            totalCards = total,
            ownedCards = owned,
            unreadTotal = unread,
            archivedCards = globalStatus.archived,
            totalRunning = globalStatus.running,
            totalNeedsYou = globalStatus.needsYou,
            machines = machines,
        )
    }.getOrNull()

    private fun toMachineCounts(envId: String, total: Long, status: StatusCounts): ThreadsShellMachineCounts =
        ThreadsShellMachineCounts(
            machineId = envId,
            totalCards = total.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
            archivedCards = status.archived.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
            runningCards = status.running.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
            needsYouCards = status.needsYou.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
        )

    private fun aggregateStatusBuckets(rawBuckets: List<*>?): StatusCounts {
        if (rawBuckets.isNullOrEmpty()) return StatusCounts()
        var archived = 0L
        var running = 0L
        var needsYou = 0L
        for (bucket in rawBuckets.filterNotNull()) {
            val count = readLong(bucket, "count")
            when (readString(bucket, "key").trim().lowercase()) {
                "archived" -> archived += count
                "running" -> running += count
                "needs_you", "needs_approval", "waiting" -> needsYou += count
            }
        }
        return StatusCounts(archived = archived, running = running, needsYou = needsYou)
    }

    fun openRawHandles(
        conversationsDbPath: String,
        shellStorePath: String?,
        penChannel: PenChannel,
        directHintsPath: String?,
    ): Triple<Any, Class<*>, Any?> {
        val topLevel = requireClass(TOP_LEVEL_CLASS)
        val baseConfig = invokeStatic(topLevel, "defaultNativeClientConfig", conversationsDbPath)
            ?: error("defaultNativeClientConfig returned null")
        val ffiPenChannel = enumConstant("$PKG.PenChannel", if (penChannel == PenChannel.DEV) "DEV" else "RELEASE")
        val config = applyConfigOverrides(baseConfig, shellStorePath, ffiPenChannel, directHintsPath)
        val handle = constructRecord(requireClass(HANDLE_CLASS), config)
        val pairingService = runCatching {
            val basePairCfg = invokeStatic(topLevel, "defaultPenPairingConfig")!!
            val pairCfg = applyPairingConfigOverrides(basePairCfg, ffiPenChannel)
            constructRecord(requireClass(PAIRING_SERVICE_CLASS), pairCfg)
        }.getOrNull()
        runCatching {
            invokeInstance(handle, "composerOutbox")?.let {
                invokeInstance(it, "setMigrationCleanupComplete", true)
            }
        }
        return Triple(handle, topLevel, pairingService)
    }

    fun applyPairingConfigOverrides(basePairCfg: Any, ffiPenChannel: Any): Any {
        if (writeProperty(basePairCfg, "channel", ffiPenChannel)) return basePairCfg
        return constructRecord(
            basePairCfg.javaClass,
            ffiPenChannel,
            readProperty(basePairCfg, "pqMode"),
            readBoolean(basePairCfg, "enforceRelayAllowlist", true),
            readBoolean(basePairCfg, "allowLoopback", false),
        )
    }

    fun applyConfigOverrides(
        baseConfig: Any,
        shellStorePath: String?,
        ffiPenChannel: Any,
        directHintsPath: String? = null,
    ): Any {
        val minCap = UniFFINativeClientBridge.MIN_PEN_SOCKET_CAP
        val penTransport = readProperty(baseConfig, "penTransport")!!
        val currentMaxActive = readInt(penTransport, "maxActiveSockets", minCap)
        val currentMaxPending = readInt(penTransport, "maxPendingOpens", minCap)
        val maxActive = maxOf(currentMaxActive, minCap)
        val maxPending = maxOf(currentMaxPending, minCap)
        val hasPenDirectHints = hasProperty(penTransport, "directHintsPath")
        val hasConfigDirectHints = hasProperty(baseConfig, "directHintsPath")

        val canMutateInPlace = hasWritableProperty(penTransport, "channel") &&
            (currentMaxActive >= minCap || hasWritableProperty(penTransport, "maxActiveSockets")) &&
            (currentMaxPending >= minCap || hasWritableProperty(penTransport, "maxPendingOpens")) &&
            (shellStorePath == null || hasWritableProperty(baseConfig, "shellStorePath")) &&
            (directHintsPath == null || !hasPenDirectHints || hasWritableProperty(penTransport, "directHintsPath")) &&
            (directHintsPath == null || !hasConfigDirectHints || hasWritableProperty(baseConfig, "directHintsPath"))
        if (canMutateInPlace) {
            writeProperty(penTransport, "channel", ffiPenChannel)
            if (currentMaxActive < minCap) writeProperty(penTransport, "maxActiveSockets", maxActive)
            if (currentMaxPending < minCap) writeProperty(penTransport, "maxPendingOpens", maxPending)
            if (directHintsPath != null) {
                if (hasPenDirectHints) writeProperty(penTransport, "directHintsPath", directHintsPath)
                if (hasConfigDirectHints) writeProperty(baseConfig, "directHintsPath", directHintsPath)
            }
            if (shellStorePath != null) writeProperty(baseConfig, "shellStorePath", shellStorePath)
            writeProperty(baseConfig, "penTransport", penTransport)
            return baseConfig
        }

        val penArgs = mutableListOf<Any?>(
            ffiPenChannel,
            readProperty(penTransport, "pqMode"),
            readBoolean(penTransport, "enforceSocketCap", true),
            maxActive,
            maxPending,
            readBoolean(penTransport, "allowLoopbackDirect", false),
            readBoolean(penTransport, "enforceRelayAllowlist", true),
        )
        if (hasPenDirectHints) penArgs += (directHintsPath ?: readNullableString(penTransport, "directHintsPath"))
        val updatedPenTransport = constructRecord(penTransport.javaClass, *penArgs.toTypedArray())

        val cfgArgs = mutableListOf<Any?>(
            readString(baseConfig, "conversationsDbPath"),
            shellStorePath ?: readNullableString(baseConfig, "shellStorePath"),
            readProperty(baseConfig, "engine"),
            readProperty(baseConfig, "conversationCache"),
            readProperty(baseConfig, "shellCache"),
            updatedPenTransport,
        )
        if (hasConfigDirectHints) cfgArgs += (directHintsPath ?: readNullableString(baseConfig, "directHintsPath"))
        return constructRecord(baseConfig.javaClass, *cfgArgs.toTypedArray())
    }
}
