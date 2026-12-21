package si.goat.mobile.features.library.memory

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.features.artifacts.ArtifactsBrowser
import si.goat.mobile.designsystem.components.GoatLibraryCard

/** RN features/workspace/LibraryTabScreen.tsx:483,510-545. */
@Composable
internal fun LibraryArtifacts(
    coreClient: GoatCoreClient,
    host: HostConnectionSummary?,
    remote: Boolean,
    query: String,
    refreshKey: Int,
    onPair: (() -> Unit)?,
    onOpen: (String, String, String, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp)) {
        if (host != null) {
            val link by remember(coreClient, host.id) { coreClient.observeEnvironmentLink(host.id) }.collectAsStateWithLifecycle()
            ArtifactsBrowser(
                host = coreClient,
                environmentId = host.id,
                machineLabel = host.name,
                connected = link.isConnected,
                connecting = link.isConnecting,
                searchQuery = query,
                refreshKey = refreshKey,
                onOpenArtifact = { onOpen(host.id, host.name, it.artifactId, false) },
                onOpenActions = { onOpen(host.id, host.name, it.artifactId, true) },
            )
        } else if (remote) {
            Text(libraryText("Artifacts are not available for this machine."), style = MaterialTheme.typography.bodyMedium)
        } else if (onPair != null) {
            GoatLibraryCard {
                Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(libraryText("Artifacts live on your machine"), style = MaterialTheme.typography.titleMedium)
                    Text(libraryText("Pair a machine to read the pages, diagrams and reports your agents saved there."))
                    Button(onClick = onPair) { Text(libraryText("Scan QR code")) }
                }
            }
        }
    }
}
