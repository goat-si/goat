package si.goat.mobile.core.ffi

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
 * Pure-Kotlin configuration and availability helpers backing [UniFFINativeClientBridge]
 * (zero reflection, 100% R8-safe via [DirectNativeClientUniFfi]).
 */
internal object UniFFINativeClientConfig {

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

    fun isAvailable(): Boolean = DirectNativeClientUniFfi.isAvailable()

    fun availabilityDiagnostic(): String = DirectNativeClientUniFfi.availabilityDiagnostic()

    fun resolveEffectiveSocketCap(configured: Int): Int =
        maxOf(configured, UniFFINativeClientBridge.MIN_PEN_SOCKET_CAP)

    fun openSession(
        conversationsDbPath: String,
        shellStorePath: String?,
        penChannel: PenChannel,
        directHintsPath: String?,
    ): NativeClientFfiSession = DirectNativeClientUniFfi.openSession(
        conversationsDbPath = conversationsDbPath,
        shellStorePath = shellStorePath,
        penChannel = penChannel,
        directHintsPath = directHintsPath,
    )
}
