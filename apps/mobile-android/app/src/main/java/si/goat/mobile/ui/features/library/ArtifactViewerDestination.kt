package si.goat.mobile.ui.features.library

import androidx.compose.foundation.layout.Column
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import si.goat.mobile.core.ArtifactRecord
import si.goat.mobile.core.ArtifactAccessDeniedException
import si.goat.mobile.core.GoatArtifactsClient
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator

/** RN ArtifactViewer route, features/workspace/LibraryTabScreen.tsx:510-524. */
@Composable
fun ArtifactViewerDestination(coreClient: GoatCoreClient, route: GoatRoute.ArtifactViewer) {
    val navigator = LocalGoatNavigator.current
    val client = coreClient as? GoatArtifactsClient
    val environmentId = route.params["environmentId"]
    val id = route.params["artifactId"]
    val machine = route.params["machineLabel"].orEmpty()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val connected = workspace.hosts.firstOrNull { it.id == environmentId }?.isOnline == true
    val cache = rememberArtifactCache(coreClient, environmentId)
    var attempt by remember(route) { mutableIntStateOf(0) }
    var record by remember(route) { mutableStateOf<ArtifactRecord?>(null) }
    var failed by remember(route) { mutableStateOf(false) }
    LaunchedEffect(cache) {
        cache?.invalidation?.collect {
            if (it != cache.generation) { record = null; failed = true }
        }
    }
    LaunchedEffect(client, route, attempt, connected, cache) {
        failed = false
        if (client == null || environmentId == null || id == null) {
            failed = true
        } else {
            try {
                record = cache?.readDetail(id)?.artifact ?: cache?.readList()?.firstOrNull { it.id == id }
                if (record == null && connected) {
                    val fetched = client.getArtifact(environmentId, id).artifact
                    if (cache?.invalidation == null || cache.invalidation?.value == cache.generation) record = fetched
                }
                if (record == null) failed = true
            }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: ArtifactAccessDeniedException) { cache?.clear(); record = null; failed = true }
            catch (_: Exception) { failed = true }
        }
    }
    val current = record
    if (current != null && client != null && environmentId != null) {
        ArtifactViewer(client, environmentId, machine, current, route.params["showActions"] == "true", connected, onBack = { navigator.goBack() }, cache = cache)
    } else Column {
        TextButton(onClick = { navigator.goBack() }) { Text(libraryText("Back")) }
        if (failed) {
            Text(libraryText("Could not load artifacts"))
            if (connected) TextButton(onClick = { attempt++ }) { Text(libraryText("Retry")) }
        } else CircularProgressIndicator()
    }
}
