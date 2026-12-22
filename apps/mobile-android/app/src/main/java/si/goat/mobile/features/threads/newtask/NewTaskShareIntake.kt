package si.goat.mobile.features.threads.newtask

import android.content.Context
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.library.projects.IncomingShareAttachment
import si.goat.mobile.features.library.projects.IncomingShareDraft
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.formatComposerAttachmentSize
import si.goat.mobile.features.threads.attach.isImageMimeOrExtension

/** The shares that wait for a task, in app-private storage. Android can end the app right after a share arrives. */
internal class IncomingShareDisk(val app: Context) {
    private val prefs = app.getSharedPreferences("goat_incoming_shares", Context.MODE_PRIVATE)

    /** An unreadable entry is dropped. */
    fun load(): List<IncomingShareDraft> {
        val saved = runCatching { JSONArray(prefs.getString(KEY, null) ?: "[]") }.getOrDefault(JSONArray())
        return (0 until saved.length()).mapNotNull { index -> runCatching { decode(saved.getJSONObject(index)) }.getOrNull() }
    }

    /** Returns once the shares are on disk. */
    fun save(shares: List<IncomingShareDraft>) {
        val edit = prefs.edit()
        if (shares.isEmpty()) edit.remove(KEY) else edit.putString(KEY, JSONArray(shares.map(::encode)).toString())
        edit.commit()
    }

    private fun encode(share: IncomingShareDraft) = JSONObject()
        .put("id", share.id).put("at", share.createdAtMs).put("text", share.text)
        .put("warnings", JSONArray(share.warnings))
        .put(
            "files",
            JSONArray(
                share.attachments.map {
                    JSONObject().put("uri", it.uri).put("name", it.name).putOpt("mimeType", it.mimeType).put("sizeBytes", it.sizeBytes)
                },
            ),
        )

    private fun decode(json: JSONObject): IncomingShareDraft {
        val files = json.getJSONArray("files")
        val warnings = json.getJSONArray("warnings")
        return IncomingShareDraft(
            id = json.getString("id"),
            createdAtMs = json.getLong("at"),
            text = json.getString("text"),
            attachments = List(files.length()) { files.getJSONObject(it) }.map {
                IncomingShareAttachment(it.getString("uri"), it.getString("name"), if (it.has("mimeType")) it.getString("mimeType") else null, it.getLong("sizeBytes"))
            },
            warnings = List(warnings.length()) { warnings.getString(it) },
        )
    }

    private companion object {
        const val KEY = "shares"
    }
}

internal val IncomingShareDraft.isEmpty: Boolean get() = text.isBlank() && attachments.isEmpty()

private fun IncomingShareDraft.composerAttachments(): List<ComposerAttachment> = attachments.mapIndexed { index, file ->
    ComposerAttachment(
        id = "share-$id-$index",
        name = file.name,
        kind = if (isImageMimeOrExtension(file.name, file.mimeType)) AttachmentKind.IMAGE else AttachmentKind.FILE,
        sizeLabel = if (file.sizeBytes > 0L) formatComposerAttachmentSize(file.sizeBytes) else "",
        uriString = file.uri,
        mimeType = file.mimeType,
        sizeBytes = file.sizeBytes,
    )
}

/** Puts [share] at the end of a draft. False, and nothing changes, when the draft is being sent or has no room for all of it. */
internal fun NewTaskFlow.addShare(requestId: String, share: IncomingShareDraft): Boolean {
    val draft = store.get(requestId)
    if (draft.submitting || draft.attachments.size + share.attachments.size > NEW_TASK_MAX_ATTACHMENTS) return false
    val text = listOf(draft.text, share.text).filter { it.isNotBlank() }.joinToString("\n")
    if (text != draft.text) controller.setText(requestId, text)
    controller.addAttachments(requestId, share.composerAttachments())
    return true
}

/** A share that arrived while this draft is open: what it is, and to take it here or drop it. */
@Composable
internal fun ParkedShareNotice(requestId: String, flow: NewTaskFlow, enabled: Boolean, modifier: Modifier = Modifier) {
    val pending by IncomingShareIntentInbox.pendingFlow.collectAsStateWithLifecycle()
    val share = pending.firstOrNull() ?: return
    var noRoom by remember(share.id) { mutableStateOf(false) }
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .background(colors.groupedCard, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            stringResource(R.string.b23_share_waiting_title),
            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
            color = colors.foreground,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
        val content = (listOf(share.text.lineSequence().firstOrNull { it.isNotBlank() }.orEmpty().trim()) + share.attachments.map { it.name })
            .filter { it.isNotEmpty() }.joinToString(" · ")
        if (content.isNotEmpty()) {
            Text(content, style = MaterialTheme.typography.bodySmall, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Text(
            when {
                noRoom -> stringResource(R.string.b23_share_no_room)
                share.warnings.isNotEmpty() -> share.warnings.joinToString(" ")
                else -> stringResource(R.string.b23_share_waiting_detail)
            },
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatSecondaryButton(
                text = stringResource(R.string.b23_share_discard),
                onClick = { IncomingShareIntentInbox.discard(context, share.id) },
            )
            if (enabled && !share.isEmpty) {
                GoatSecondaryButton(
                    text = stringResource(R.string.b23_share_add_here),
                    onClick = {
                        noRoom = !flow.addShare(requestId, share)
                        if (!noRoom) {
                            // On disk before the share is dropped, so a kill in between loses neither.
                            flow.store.flush()
                            IncomingShareIntentInbox.consume(share.id)
                        }
                    },
                )
            }
        }
    }
}

/** The files of [share] that already are private copies. */
internal fun IncomingShareDraft.copiedFiles(): Set<String> = attachments.mapNotNullTo(HashSet()) { file -> file.uri.takeIf { Uri.parse(it).scheme == "file" } }
