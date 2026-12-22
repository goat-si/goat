package si.goat.mobile.features.git

import java.lang.ref.WeakReference
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime

/**
 * Finds the live runtime behind the client a screen holds. The app hands screens a [HotShellOverlayGoatCoreClient]
 * around a [CutoverGatedGoatCoreClient], so a cast to [LiveGoatCoreClient] is null there. The live client builds one
 * [LiveGitHostCalls], which registers its runtime here (the pattern of `LiveSettingsBeta17Registry`). The gate builds
 * the live client only after the cutover, so nothing resolves before it. Resolve on every call: the live client can
 * arrive after the screen.
 */
internal object LiveHostRuntimeRegistry {
    @Volatile private var runtimeRef: WeakReference<LiveGoatCoreClientRuntime>? = null

    fun register(runtime: LiveGoatCoreClientRuntime) {
        runtimeRef = WeakReference(runtime)
    }

    fun clearForTesting() {
        runtimeRef = null
    }

    /** Whether [client] talks to real hosts (now or once its live client is up); previews and unbound clients do not. */
    fun reachesLiveHosts(client: GoatCoreClient): Boolean =
        client is LiveGoatCoreClient || client is CutoverGatedGoatCoreClient || client is HotShellOverlayGoatCoreClient

    fun resolve(client: GoatCoreClient): LiveGoatCoreClientRuntime? = when (client) {
        is LiveGoatCoreClient -> client.runtime
        is CutoverGatedGoatCoreClient, is HotShellOverlayGoatCoreClient -> runtimeRef?.get()
        else -> null
    }
}
