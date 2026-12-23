package si.goat.mobile.features.threads.detail

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType

internal enum class ThreadRestoreChange(@param:StringRes val label: Int) {
    CREATED(R.string.b25_restore_created), MODIFIED(R.string.b25_restore_modified), DELETED(R.string.b25_restore_deleted),
}

/** [isEditedOutside] marks a file whose own edits would be lost (`dirtyConflicts`). */
internal data class ThreadRestoreFile(val path: String, val change: ThreadRestoreChange, val isEditedOutside: Boolean)

internal object ThreadRestoreFiles {
    /** The files of a `CheckpointRestorePlan` (goat2-contracts checkpoint_restore.rs), those that would lose edits first. */
    fun of(plan: JSONObject): List<ThreadRestoreFile> {
        val dirty = plan.optJSONArray("dirtyConflicts").strings().toSet()
        val listed = listOf("created" to ThreadRestoreChange.CREATED, "modified" to ThreadRestoreChange.MODIFIED, "deleted" to ThreadRestoreChange.DELETED)
            .flatMap { (key, change) ->
                val files = plan.optJSONArray(key)
                (0 until (files?.length() ?: 0)).mapNotNull { files?.optJSONObject(it)?.optString("path")?.trim()?.ifEmpty { null } }
                    .map { ThreadRestoreFile(it, change, it in dirty) }
            }
        return listed.sortedWith(compareByDescending<ThreadRestoreFile> { it.isEditedOutside }.thenBy { it.path })
    }

    private fun JSONArray?.strings(): List<String> = (0 until (this?.length() ?: 0)).map { this!!.optString(it).trim() }.filter { it.isNotEmpty() }
}

private const val FILES_SHOWN = 20

/** Which files a restore changes, so a person sees whose edits would go (web `CheckpointRestorePreview.tsx`). */
@Composable
internal fun ThreadRestoreFileList(files: List<ThreadRestoreFile>) {
    val colors = GoatTheme.colors
    // Files that lose edits are never folded into the count.
    val shown = files.take(maxOf(FILES_SHOWN, files.count { it.isEditedOutside }))
    Column(
        Modifier.fillMaxWidth().padding(horizontal = GoatLayout.ScreenHorizontalPadding).testTag("thread-restore-files"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        for (file in shown) {
            Column {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(file.change.label), style = GoatType.Caption, color = colors.foregroundMuted)
                    Text(
                        file.path, style = GoatType.Caption.copy(fontFamily = FontFamily.Monospace), color = colors.foreground,
                        maxLines = 3, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                    )
                }
                if (file.isEditedOutside) Text(stringResource(R.string.b25_restore_outside), style = GoatType.Caption, color = colors.danger)
            }
        }
        val more = files.size - shown.size
        if (more > 0) Text(pluralStringResource(R.plurals.b25_restore_more, more, more), style = GoatType.Caption, color = colors.foregroundMuted)
    }
}
