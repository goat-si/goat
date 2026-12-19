package si.goat.mobile.ui.features.library

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext
import si.goat.mobile.core.ArtifactCache
import si.goat.mobile.core.EncryptedArtifactCache
import si.goat.mobile.core.GoatArtifactCacheScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.cutover.AndroidEncryptedSecretStore

internal val LocalArtifactCacheFactory = staticCompositionLocalOf<(Context, String) -> ArtifactCache> {
    { context, scope -> EncryptedArtifactCache(AndroidEncryptedSecretStore.open(context), scope) }
}

/** RN features/artifacts/useArtifactCache.ts:62-77: share only within one pairing generation. */
@Composable
internal fun rememberArtifactCache(client: GoatCoreClient, environment: String?): ArtifactCache? {
    val context = LocalContext.current
    val factory = LocalArtifactCacheFactory.current
    val scope = environment?.let { (client as? GoatArtifactCacheScope)?.artifactCacheScope(it) }
    return remember(context, factory, scope, environment) {
        if (scope == null) null
        else factory(context, "${environment.length}:$environment:$scope")
    }
}
