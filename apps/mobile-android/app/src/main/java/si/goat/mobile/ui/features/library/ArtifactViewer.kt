package si.goat.mobile.ui.features.library

import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.ARTIFACT_MAX_PINNED_VERSIONS
import si.goat.mobile.core.ArtifactRecord
import si.goat.mobile.core.GoatArtifactsClient
import si.goat.mobile.core.ArtifactCache
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatLibrarySource
import si.goat.mobile.ui.components.GoatLibraryChartFallback
import si.goat.mobile.ui.components.GoatLibrarySheet
import si.goat.mobile.ui.theme.GoatTheme

/** RN features/artifacts/ArtifactViewerScreen.tsx:31-145 and ArtifactsBrowser.tsx:555-807. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ArtifactViewer(client: GoatArtifactsClient, environmentId: String, machine: String, initial: ArtifactRecord,
                   initialActions: Boolean, connected: Boolean, onBack: () -> Unit, cache: ArtifactCache? = null) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val shareLabel = libraryText("Share")
    val controller = remember(client, environmentId, initial.id, cache) { ArtifactViewerController(client, environmentId, initial.id, initial.latestVersion, scope, cache) }
    val state by controller.state.collectAsStateWithLifecycle()
    val detail = state.detail
    val selected = state.selected
    val text = state.text
    val error = state.error
    val busy = state.busy
    var sheet by remember(initial.id) { mutableStateOf("") }
    var showInitialActions by remember(initial.id) { mutableStateOf(initialActions) }
    var renaming by remember(initial.id) { mutableStateOf(false) }
    var renameError by remember(initial.id) { mutableStateOf(false) }
    var rename by remember(initial.id) { mutableStateOf(initial.title) }
    var deleting by remember(initial.id) { mutableStateOf(false) }
    var showSource by remember(initial.id) { mutableStateOf(false) }
    val saveFile = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        if (uri != null && text != null) scope.launch {
            try { saveArtifactText(context, uri, text) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { controller.report("Could not save file.") }
        }
    }
    LaunchedEffect(controller, connected) { controller.cancel(); controller.load(connected) }
    LaunchedEffect(controller, cache) {
        cache?.invalidation?.collect { if (it != cache.generation) controller.invalidate() }
    }
    DisposableEffect(controller) { onDispose { controller.cancel() } }
    LaunchedEffect(detail) {
        if (detail != null && showInitialActions) { sheet = "more"; showInitialActions = false }
    }
    BackHandler { if (sheet.isNotEmpty()) { sheet = ""; renaming = false; deleting = false } else onBack() }
    val artifact = detail?.artifact ?: initial
    val versions = detail?.versions.orEmpty()
    Surface(Modifier.fillMaxSize(), color = GoatTheme.colors.screen, contentColor = GoatTheme.colors.foreground) {
    Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars).navigationBarsPadding().imePadding().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            TextButton(onClick = onBack) { Text(libraryText("Back")) }
            Column { Text(artifact.title, style = MaterialTheme.typography.titleLarge); Text(machine) }
        }
        if (error != null) { Text(libraryFormat(error, "max" to ARTIFACT_MAX_PINNED_VERSIONS.toString())); if (connected && !state.denied) TextButton(onClick = { controller.load() }) { Text(libraryText("Retry")) } }
        if (detail == null && error == null) { if (connected) CircularProgressIndicator() else Text(libraryText("Could not load artifacts")) }
        if (detail != null) {
            val versionLabel = libraryFormat("v{version} of {count}", "version" to selected.toString(), "count" to artifact.versionCount.toString())
            val latestLabel = if (selected == artifact.latestVersion) " · ${libraryText("Latest")}" else ""
            val sourceLabel = libraryText(if (connected) "Live" else if (text != null) "Cached copy" else "Not available offline")
            Text("${artifactKindLabel(artifact.kind)} · $versionLabel$latestLabel · $machine · $sourceLabel", style = MaterialTheme.typography.labelSmall)
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                versions.forEach { version ->
                    val versionAccessibility = libraryFormat("Version {version}", "version" to version.version.toString())
                    GoatFilterPill(label = "v${version.version}", selected = selected == version.version, onClick = { if (connected) controller.select(version.version) else controller.selectOffline(version.version) }, modifier = Modifier.semantics { contentDescription = versionAccessibility })
                }
            }
            val current = versions.find { it.version == selected }
            val pinAccessibility = libraryText(if (current?.pinned == true) "Unpin this version" else "Pin this version")
            if (current != null) TextButton(modifier = Modifier.semantics { contentDescription = pinAccessibility }, enabled = connected && !busy && (current.pinned || versions.count { it.pinned } < ARTIFACT_MAX_PINNED_VERSIONS), onClick = {
                controller.pin(current.version, !current.pinned)
            }) { Text(libraryText(if (current.pinned) "Unpin" else "Pin")) }
            if (current != null && !connected) Text(libraryFormat("Connect to {machine} to change pins.", "machine" to machine), style = MaterialTheme.typography.bodySmall)
            else if (current != null && !current.pinned && versions.count { it.pinned } >= ARTIFACT_MAX_PINNED_VERSIONS) Text(libraryFormat("{max} versions are pinned, the most an artifact keeps. Unpin one to pin this one.", "max" to ARTIFACT_MAX_PINNED_VERSIONS.toString()), style = MaterialTheme.typography.bodySmall)
            Box(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
                if (text == null && error == null && connected) CircularProgressIndicator() else if (text == null && !connected) Text(libraryFormat("This version was never opened on this phone. Connect to {machine} to read it.", "machine" to machine)) else if (text == null) Text(libraryText("Could not load artifacts")) else if (!showSource && artifact.kind in setOf("html", "svg")) ArtifactHtml(artifact.kind, text!!)
                else if (!showSource && artifact.kind == "chart_json") GoatLibraryChartFallback(text!!)
                else GoatLibrarySource(text!!, artifactSourceLanguage(artifact).let { if (it == artifact.kind) artifactKindLabel(it) else it })
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                TextButton(onClick = { showSource = !showSource }) { Text(libraryText(if (showSource) "Preview" else "Source")) }
                TextButton(onClick = { sheet = "versions" }) { Text(libraryText("Versions")) }
                TextButton(enabled = text != null, onClick = { sheet = "share" }) { Text(libraryText("Share")) }
                TextButton(onClick = { sheet = "more" }) { Text(libraryText("More")) }
            }
        }
    }
    }
    if (sheet.isNotEmpty()) GoatLibrarySheet(onDismiss = { sheet = ""; renaming = false; deleting = false }) {
        Column(Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            when (sheet) {
                "share" -> {
                    Text(libraryText("Share"), style = MaterialTheme.typography.titleLarge)
                    TextButton(onClick = { try { val intent = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text); context.startActivity(Intent.createChooser(intent, shareLabel)) } catch (_: Exception) { controller.report("Could not share artifact.") } }) { Text(libraryText("Share text")) }
                    TextButton(onClick = { try { clipboard.setText(AnnotatedString(text.orEmpty())); sheet = "" } catch (_: Exception) { controller.report("Could not copy text.") } }) { Text(libraryText("Copy")) }
                    TextButton(onClick = { try { saveFile.launch(artifactExportName(artifact)); sheet = "" } catch (_: Exception) { controller.report("Could not save file.") } }) { Text(libraryText("Save file")) }
                }
                "versions" -> {
                    Text(libraryText("Versions"), style = MaterialTheme.typography.titleLarge)
                    versions.forEach { version -> Row {
                        TextButton(onClick = { if (connected) controller.select(version.version) else controller.selectOffline(version.version); sheet = "" }) { Text("v${version.version}") }
                        TextButton(enabled = connected && !busy && (version.pinned || versions.count { it.pinned } < ARTIFACT_MAX_PINNED_VERSIONS), onClick = { controller.pin(version.version, !version.pinned) }) { Text(libraryText(if (version.pinned) "Unpin" else "Pin")) }
                        TextButton(enabled = connected && !busy, onClick = { controller.restore(version.version, artifact.latestVersion) { sheet = "" } }) { Text(libraryText("Restore")) }
                    } }
                }
                "more" -> {
                    Text(libraryText("More"), style = MaterialTheme.typography.titleLarge)
                    when {
                        deleting -> {
                            Text(libraryFormat("Delete {title} and its {count} versions?", "title" to artifact.title, "count" to artifact.versionCount.toString()))
                            TextButton(enabled = connected && !busy, onClick = { controller.delete(artifact.latestVersion) { sheet = ""; onBack() } }) { Text(libraryText("Delete")) }
                            TextButton(onClick = { deleting = false }) { Text(libraryText("Cancel")) }
                        }
                        renaming -> {
                            OutlinedTextField(value = rename, onValueChange = { rename = it; renameError = false }, singleLine = true)
                            if (renameError) Text(libraryText("Enter a title of 1 to 200 characters without control characters."))
                            TextButton(enabled = connected && !busy, onClick = { if (!validArtifactTitle(rename)) renameError = true else controller.rename(rename.trim()) { renaming = false } }) { Text(libraryText("Save")) }
                            TextButton(onClick = { renaming = false }) { Text(libraryText("Cancel")) }
                        }
                        else -> {
                            TextButton(enabled = connected && !busy, onClick = { rename = artifact.title; renaming = true }) { Text(libraryText("Rename")) }
                            TextButton(enabled = connected && !busy, onClick = { controller.star(!artifact.starred) }) { Text(libraryText(if (artifact.starred) "Unstar" else "Star")) }
                            TextButton(enabled = connected && !busy, onClick = { deleting = true }) { Text(libraryText("Delete")) }
                        }
                    }
                }
            }
            if (error != null) Text(libraryFormat(error, "max" to ARTIFACT_MAX_PINNED_VERSIONS.toString()))
            Spacer(Modifier.height(24.dp))
        }
    }
}
