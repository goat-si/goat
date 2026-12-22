package si.goat.mobile.features.notes

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.DomainEmptyState
import si.goat.mobile.designsystem.components.DomainHeader
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.navigation.LocalGoatNavigator

/** What a computer with a notes service announces in phone_hello. GOAT 2 has no such service yet, so none does. */
internal const val NOTES_CAPABILITY: String = "notes/1"

internal suspend fun GoatCoreClient.servesNotes(environmentId: String): Boolean =
    (loadNotesEnvironmentAccess(environmentId) as? CoreValueResult.Success)?.value?.isServed == true

/** The paired computers that serve notes. Null until they were asked. */
@Composable
internal fun rememberNotesComputers(coreClient: GoatCoreClient): Set<String>? {
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val computers = workspace.hosts.map { it.id to it.isOnline }
    // A computer is online a moment before it says what it can do, and that message changes these.
    val capabilities = remember(coreClient) { (coreClient as? GoatLibraryClient)?.libraryPhoneCapabilities ?: MutableStateFlow(emptyMap()) }
    val announced by capabilities.collectAsStateWithLifecycle()
    val serving by produceState<Set<String>?>(null, coreClient, computers, announced) {
        value = computers.map { it.first }.filterTo(HashSet()) { coreClient.servesNotes(it) }
    }
    return serving
}

/**
 * Draws a Notes screen only when a computer can answer it: [environmentId], or any computer when it is null. A link can
 * still lead here, so the page says why there is nothing to see. Notes saved on this phone are kept.
 */
@Composable
internal fun NotesServiceGate(
    coreClient: GoatCoreClient,
    environmentId: String? = null,
    content: @Composable (computers: Set<String>) -> Unit,
) {
    val computers = rememberNotesComputers(coreClient)
    if (computers != null && (if (environmentId == null) computers.isNotEmpty() else environmentId in computers)) return content(computers)
    val navigator = LocalGoatNavigator.current
    Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen).statusBarsPadding()) {
        DomainHeader(title = stringResource(R.string.a8_notes_title), onBack = { navigator.goBack() }, showBottomBorder = true)
        if (computers != null) {
            DomainEmptyState(
                title = stringResource(R.string.b24_notes_unavailable_title),
                message = stringResource(R.string.b24_notes_unavailable_message),
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 16.dp),
            )
        }
    }
}
