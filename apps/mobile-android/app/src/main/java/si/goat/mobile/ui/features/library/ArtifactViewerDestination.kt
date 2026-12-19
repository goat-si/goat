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
import kotlinx.coroutines.CancellationException
import si.goat.mobile.core.ArtifactRecord
import si.goat.mobile.core.GoatArtifactsClient
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator

/** RN ArtifactViewer route, features/workspace/LibraryTabScreen.tsx:510-524. */
@Composable
fun ArtifactViewerDestination(client: GoatArtifactsClient?, route: GoatRoute.ArtifactViewer) {
    val navigator = LocalGoatNavigator.current
    val environmentId = route.params["environmentId"]
    val id = route.params["artifactId"]
    val machine = route.params["machineLabel"].orEmpty()
    var attempt by remember(route) { mutableIntStateOf(0) }
    var record by remember(route) { mutableStateOf<ArtifactRecord?>(null) }
    var failed by remember(route) { mutableStateOf(false) }
    LaunchedEffect(client, route, attempt) {
        failed = false
        if (client == null || environmentId == null || id == null) {
            failed = true
        } else {
            try { record = client.getArtifact(environmentId, id).artifact }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { failed = true }
        }
    }
    val current = record
    if (current != null && client != null && environmentId != null) {
        ArtifactViewer(client, environmentId, machine, current, route.params["showActions"] == "true", onBack = { navigator.goBack() })
    } else Column {
        TextButton(onClick = { navigator.goBack() }) { Text(libraryText("Back")) }
        if (failed) {
            Text(libraryText("Could not load artifacts"))
            TextButton(onClick = { attempt++ }) { Text(libraryText("Retry")) }
        } else CircularProgressIndicator()
    }
}
