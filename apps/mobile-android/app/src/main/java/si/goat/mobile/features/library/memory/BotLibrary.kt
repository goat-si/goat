package si.goat.mobile.features.library.memory

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Image
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.features.bots.BotLibraryContent
import si.goat.mobile.features.bots.BotLibraryFile
import si.goat.mobile.features.bots.BotLibraryListing
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.media.studio.decodeBoundedMediaBitmap
import si.goat.mobile.designsystem.components.GoatFilterPill
import si.goat.mobile.designsystem.components.GoatLibraryRow
import si.goat.mobile.designsystem.components.GoatLibrarySectionHeader
import si.goat.mobile.designsystem.components.GoatLibrarySheet
import si.goat.mobile.designsystem.l10n.appCopy

/** RN features/goat-bot/MobileBotLibrary.tsx:41-213. */
@Composable
internal fun BotLibrary(client: GoatBotLibraryClient, environmentId: String, connected: Boolean) {
    val tr = appCopy()
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var attempt by remember(environmentId) { mutableIntStateOf(0) }
    var listing by remember(environmentId) { mutableStateOf<BotLibraryListing?>(null) }
    var failed by remember(environmentId) { mutableStateOf(false) }
    var query by remember(environmentId) { mutableStateOf("") }
    var filter by remember(environmentId) { mutableStateOf(BotLibraryFilter.ALL) }
    var limit by remember(environmentId) { mutableIntStateOf(20) }
    var opening by remember(environmentId) { mutableStateOf<String?>(null) }
    var message by remember(environmentId) { mutableStateOf<String?>(null) }
    var preview by remember(environmentId) { mutableStateOf<Pair<BotLibraryFile, BotLibraryContent>?>(null) }
    LaunchedEffect(client, environmentId, connected, attempt) {
        listing = null
        failed = false
        if (connected) try { listing = client.listBotLibraryFiles(environmentId) }
        catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { failed = true }
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        when {
            !connected -> Text(libraryFormat("Files are unavailable while {botName} is offline.", "botName" to "GOAT Bot"))
            failed -> { Text(libraryText("Couldn't load GOAT Bot's files.")); TextButton(onClick = { attempt++ }) { Text(libraryText("Try again")) } }
            listing == null -> Text(libraryText("Loading files…"))
            listing!!.files.isEmpty() -> {
                Text(libraryText("No files yet"), style = MaterialTheme.typography.titleMedium)
                Text(libraryFormat("Files {botName} saves will appear here.", "botName" to "GOAT Bot"))
                Text(libraryText("Files every bot saved on this computer. They aren't kept apart per bot."))
            }
            else -> {
                OutlinedTextField(value = query, onValueChange = { query = it.take(256); limit = 20 }, singleLine = true,
                    label = { Text(libraryFormat("Search {botName}'s files", "botName" to "GOAT Bot")) }, placeholder = { Text(libraryText("Search files")) }, modifier = Modifier.fillMaxWidth())
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    BotLibraryFilter.entries.forEach { value ->
                        GoatFilterPill(label = libraryText(when (value) { BotLibraryFilter.ALL -> "All"; BotLibraryFilter.MEDIA -> "Media"; BotLibraryFilter.FILES -> "Files" }),
                            selected = filter == value, onClick = { filter = value; limit = 20 })
                    }
                }
                Text(libraryText("Files every bot saved on this computer. They aren't kept apart per bot."), style = MaterialTheme.typography.bodySmall)
                val matching = filterBotLibraryFiles(listing!!.files, filter, query)
                if (listing!!.truncated) Text(libraryFormat("Showing the newest {count} files only. Older files aren't listed.", "count" to listing!!.files.size.toString()))
                if (matching.isEmpty()) Text(if (query.isBlank()) libraryText("No files of this kind yet.") else libraryFormat("No files match “{query}”.", "query" to query.trim()))
                val today = LocalDate.now()
                val shown = matching.take(limit)
                listOf(tr("Today"), tr("This week"), tr("Older")).forEach { period ->
                    val files = shown.filter { file ->
                        val date = Instant.ofEpochMilli(file.modifiedAtMs).atZone(ZoneId.systemDefault()).toLocalDate()
                        val days = java.time.temporal.ChronoUnit.DAYS.between(date, today)
                        when (period) { "Today" -> days <= 0; "This week" -> days in 1..6; else -> days > 6 }
                    }
                    if (files.isNotEmpty()) {
                        GoatLibrarySectionHeader(libraryText(period))
                        files.forEach { file ->
                            val name = file.relativePath.substringAfterLast('/')
                            val folder = file.relativePath.substringBeforeLast('/', "")
                            val detail = listOf(folder, memoryBytes(file.size)).filter { it.isNotEmpty() }.joinToString(" · ")
                            val openLabel = libraryFormat("Open {name}", "name" to name)
                            val isMedia = filterBotLibraryFiles(listOf(file), BotLibraryFilter.MEDIA, "").isNotEmpty()
                            GoatLibraryRow(name, detail, modifier = Modifier.semantics { contentDescription = openLabel },
                                onClick = if (opening == null) ({
                                    scope.launch {
                                        opening = file.relativePath; message = null
                                        try {
                                            val content = client.readBotLibraryFile(environmentId, file.relativePath)
                                            if (content.mimeType.startsWith("image/")) preview = file to content
                                            else shareBotLibraryFile(context, file.relativePath, content)
                                        } catch (cancelled: CancellationException) { throw cancelled }
                                        catch (_: Exception) { message = tr("Couldn't load GOAT Bot's files.") }
                                        finally { opening = null }
                                    }
                                }) else null, leading = { Icon(if (isMedia) Icons.Rounded.Image else Icons.Rounded.Description, contentDescription = null) })
                        }
                    }
                }
                if (matching.size > limit) TextButton(onClick = { limit += 20 }) { Text(libraryFormat("Show more ({count})", "count" to (matching.size - limit).toString())) }
                if (opening != null) Text(libraryText("Opening…"))
                message?.let { Text(libraryText(it)) }
            }
        }
    }
    preview?.let { (file, content) ->
        GoatLibrarySheet(onDismiss = { preview = null }) {
            Column {
                Row { TextButton(onClick = { preview = null }) { Text(libraryText("Close")) }
                    TextButton(onClick = { try { shareBotLibraryFile(context, file.relativePath, content) } catch (_: Exception) { message = "Could not open the share sheet. Try again." } }) { Text(libraryText("Share")) } }
                var decoded by remember(content) { mutableStateOf<ImageBitmap?>(null) }
                var decodeFinished by remember(content) { mutableStateOf(false) }
                LaunchedEffect(content) {
                    decoded = null
                    decodeFinished = false
                    decoded = withContext(Dispatchers.Default) {
                        decodeBoundedMediaBitmap(content.bytes, targetWidthPx = 2048)?.image
                            ?: runCatching { BitmapFactory.decodeByteArray(content.bytes, 0, content.bytes.size)?.asImageBitmap() }.getOrNull()
                    }
                    decodeFinished = true
                }
                val image = decoded
                when {
                    image != null -> Image(image, contentDescription = file.relativePath.substringAfterLast('/'), modifier = Modifier.fillMaxWidth())
                    decodeFinished -> Text(libraryText("Image unavailable"))
                    else -> CircularProgressIndicator(modifier = Modifier.padding(16.dp).size(24.dp), strokeWidth = 2.dp)
                }
            }
        }
    }
}
