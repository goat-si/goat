package si.goat.mobile.gallery

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.memory.MemoryEditDraftState
import si.goat.mobile.features.memory.MemoryEditSheetView
import si.goat.mobile.features.memory.MemoryEntry
import si.goat.mobile.features.memory.MemoryEntryCardView
import si.goat.mobile.features.memory.MemoryMutationKind
import si.goat.mobile.features.memory.MemoryMutationStatus
import si.goat.mobile.features.memory.MemoryPendingQueueStrip
import si.goat.mobile.features.memory.PendingMemoryMutation

/**
 * Headless Light and Dark renders of the Memory screen pieces restyled onto the shared components
 * (lane A4 PR 2): entry cards with capsule Edit and Delete, the pending queue strip, and the edit
 * sheet with plain inputs. PNGs land in build/outputs/memory-restyle/ for PR evidence (the component gallery clears its own folder).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class MemoryRestyleRenderTest {

    private val outputDir = File("build/outputs/memory-restyle")

    private val entry = MemoryEntry.previewCatalog.first { !it.readOnly }
    private val pending = PendingMemoryMutation(
        mutationId = "m-1",
        entryId = entry.entryId,
        targetBucket = entry.bucket,
        targetScope = entry.scope,
        expectedRevision = entry.revision,
        kind = MemoryMutationKind.Edit(title = entry.title, content = entry.content, tags = entry.tags),
        status = MemoryMutationStatus.Queued,
        queuedAtMs = 1_765_001_000_000L,
    )
    private val conflict = pending.copy(
        mutationId = "m-2",
        status = MemoryMutationStatus.Conflict(actualRevision = "r-9"),
    )
    private val draft = MemoryEditDraftState(
        entryId = entry.entryId,
        expectedRevision = entry.revision,
        bucket = entry.bucket,
        scope = entry.scope,
        title = entry.title,
        content = entry.content,
        tagsText = entry.tags.joinToString(", "),
    )

    @Test
    fun memoryPiecesRenderOnTheSharedComponentsInLightAndDark() {
        outputDir.mkdirs()
        ComponentHost().use { host ->
            val shots = mutableListOf<Bitmap>()
            for (dark in listOf(false, true)) {
                host.show(darkTheme = dark) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        MemoryEntryCardView(entry = entry, onEdit = {}, onDelete = {})
                        MemoryPendingQueueStrip(
                            pendingMutations = listOf(pending),
                            conflictedMutations = listOf(conflict),
                            isFlushing = false,
                            onFlush = {},
                            onCancel = {},
                            onDismissConflict = {},
                        )
                        Box(Modifier.fillMaxWidth().height(520.dp)) {
                            MemoryEditSheetView(
                                draft = draft,
                                onCancel = {},
                                onSubmit = {},
                                onTitleChange = {},
                                onContentChange = {},
                                onTagsTextChange = {},
                            )
                        }
                    }
                }
                // The restyle keeps every action reachable and labelled.
                listOf("Edit", "Delete", "Flush queue", "Cancel", "Queue Edit").forEach { label ->
                    val node = host.nodes().firstOrNull { n ->
                        n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label }
                    }
                    assertTrue("'$label' is on screen", node != null)
                    val heightDp = node!!.size.height / host.density
                    assertTrue("'$label' is ${heightDp}dp high", heightDp >= 47.5f)
                }
                assertTrue("the edit sheet has editable fields", host.nodes().count {
                    it.config.getOrNull(androidx.compose.ui.semantics.SemanticsActions.SetText) != null
                } == 3)
                val bitmap = host.renderContent()
                val theme = if (dark) "dark" else "light"
                ComponentHost.writePng(bitmap, File(outputDir, "a4-memory-$theme.png"))
                assertTrue("$theme render is ${bitmap.width}x${bitmap.height}px, content ${host.contentHeightDp}dp", bitmap.height > 200)
                shots += bitmap
            }
            val sheet = Bitmap.createBitmap(shots.sumOf { it.width }, shots.maxOf { it.height }, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(sheet)
            canvas.drawColor(Color.rgb(40, 40, 40))
            var left = 0f
            shots.forEach { canvas.drawBitmap(it, left, 0f, null); left += it.width }
            ComponentHost.writePng(sheet, File(outputDir, "a4-memory.png"))
        }
    }
}
