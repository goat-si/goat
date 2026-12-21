package si.goat.mobile.core.ffi

import si.goat.mobile.core.push.RustDiagnosticsCollector
import si.goat.mobile.core.push.RustNotificationCoordinator
import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.features.library.RustMemoryStoreHandle
import si.goat.mobile.features.settings.RustPreferencesStoreBinding
import si.goat.mobile.features.settings.RustSettingsSuiteStoreBinding
import si.goat.mobile.navigation.RustDeepLinkRouter
import si.goat.mobile.navigation.RustWave2ConversationFindHandle

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object Wave2DirectCorePlatformUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun redactDiagnosticText(rawText: String): String? = null
    fun createDiagnosticsCollector(maxEntries: Int): RustDiagnosticsCollector? = null
    fun createNotificationCoordinator(coalesceWindowMs: Long): RustNotificationCoordinator? = null
    fun openMemoryStore(environmentId: String): RustMemoryStoreHandle? = null
    fun openPreferencesStore(rawJson: String?): RustPreferencesStoreBinding? = null
    fun openSettingsSuiteStore(): RustSettingsSuiteStoreBinding? = null
    fun createDeepLinkRouter(maxEntries: Int): RustDeepLinkRouter? = null
    fun validateDeepLinkUrl(rawUrl: String): Boolean? = null
    fun createConversationFindHandle(): RustWave2ConversationFindHandle? = null
    fun wireRedactDiagnosticsText(text: String): String? = null
    fun wireRedactDiagnosticsJson(jsonStr: String): String? = null
    fun wireParseHostScopedIdJson(raw: String): String? = null
    fun wireClassifyRpcErrorJson(inputJson: String): String? = null
    fun wireFormatRelativeTimeJson(iso: String, nowMs: Long): String? = null
    fun wireSortPriorityThreadsJson(inputJson: String): String? = null
    fun normalizePushPayloadJson(
        platform: RustPushPlatform?,
        payloadJson: String,
    ): RustNormalizedPushNotification? = null
    fun normalizePushPayloadMap(
        platform: RustPushPlatform?,
        entries: Map<String, String>,
    ): RustNormalizedPushNotification? = null
}
