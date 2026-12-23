package si.goat.mobile.core.ffi

import si.goat.mobile.features.artifacts.RustArtifactCacheLimits
import si.goat.mobile.features.artifacts.RustArtifactExportSpec
import si.goat.mobile.features.artifacts.RustArtifactWireFrame
import si.goat.mobile.features.artifacts.RustWave2ArtifactStoreHandle
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.richcontent.RustWave2RichContentBindings
import si.goat.mobile.features.usage.RustUsageResetCountdown
import si.goat.mobile.features.usage.RustWave2UsageAndQueueOpsHandle
import si.goat.mobile.features.voice.live.RustWave2LiveVoiceAdapter

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings are absent.
 */
internal object Wave2DirectRichAndMediaUniFfi {
    fun isNativeRichContentBound(): Boolean = false
    val richContentBindings: RustWave2RichContentBindings? = null

    fun artifactDefaultCacheLimits(): RustArtifactCacheLimits? = null
    fun createArtifactStore(limits: RustArtifactCacheLimits): RustWave2ArtifactStoreHandle? = null
    fun artifactResolveExportSpec(title: String, kind: String): RustArtifactExportSpec? = null
    fun artifactValidateWireFrame(frameJson: String, phoneOnly: Boolean): RustArtifactWireFrame? = null
    fun createBotSessionStore(): RustWave2BotSessionAdapter = LocalWave2BotSessionAdapter()
    fun usageQueueSchemaVersion(): Int? = null
    fun createUsageAndQueueOpsHandle(): RustWave2UsageAndQueueOpsHandle? = null
    fun usageNormalizeProviderKind(raw: String): Pair<Boolean, String?> = false to null
    fun usageCalculateResetCountdown(
        resetsAtRfc3339: String?,
        resetsAtEpochMs: Long?,
        nowEpochMs: Long,
        observedAtEpochMs: Long?,
        windowDurationMins: Int?,
    ): RustUsageResetCountdown? = null
    fun usageSanitizeWidgetDeepLink(url: String): String? = null
    fun createLiveVoiceSession(environmentId: String): RustWave2LiveVoiceAdapter? = null
}
