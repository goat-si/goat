package si.goat.mobile.contactsheet

import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import java.io.File
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.bots.face.BotFaceEngine
import si.goat.mobile.features.bots.face.BotFaceLibrary
import si.goat.mobile.features.bots.face.BotFaceLook
import si.goat.mobile.features.bots.face.BotFacePaint
import si.goat.mobile.features.bots.face.BotFacePicture
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.tab.botFaceShapes

/**
 * Faces drawn by the shared engine, in build/outputs/bot-face/. It needs a build of the library for this machine and is
 * skipped without one. native/goat-pen-rs/README.md builds it; pass it to the test JVM with
 * -Duniffi.component.goat_client_core.libraryOverride=<file> and JNA's loader with -Djna.boot.library.path=<folder>.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class BotFaceContactSheetTest {
    private val folder = File("build/outputs/bot-face")
    private val density = 2f

    @Before fun needsTheLibrary() {
        assumeTrue(BotFaceLibrary.isLinked)
        folder.mkdirs()
    }

    private fun look(rig: String, accent: Color?, isDark: Boolean) =
        if (isDark) BotFaceLook(rig, accent, Color(0xFFF2F3F6), Color(0xFF16171B), true) else BotFaceLook(rig, accent, Color(0xFF16171B), Color.White, false)

    private fun paint(look: BotFaceLook, sizeDp: Float) =
        BotFacePaint(look, sizeDp, checkNotNull(BotFaceLibrary.rest(look.rig, BotFaceState.IDLE)).bounds())

    private class Cell(val paint: BotFacePaint, val picture: BotFacePicture, val sizeDp: Float)

    private fun sheet(name: String, isDark: Boolean, cellDp: Float, rows: List<List<Cell>>) {
        val cell = cellDp * density
        val sheet = Bitmap.createBitmap((rows.maxOf { it.size } * cell).toInt(), (rows.size * cell).toInt(), Bitmap.Config.ARGB_8888)
        val canvas = Canvas(sheet).apply { drawColor((if (isDark) Color(0xFF16171B) else Color.White).toArgb()) }
        rows.forEachIndexed { y, row ->
            row.forEachIndexed { x, face ->
                val side = face.sizeDp * density
                val saved = canvas.save()
                canvas.translate(x * cell + (cell - side) / 2, y * cell + (cell - side) / 2)
                face.paint.draw(canvas, face.picture, side)
                canvas.restoreToCount(saved)
            }
        }
        File(folder, "$name-${if (isDark) "dark" else "light"}.png").outputStream().use { sheet.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Test fun everyStateShapeAndSize() {
        val violet = Color(0xFF8B5CF6)
        val accents = listOf(0xFF2F7D5B, 0xFFC2410C, 0xFF1D4ED8, 0xFFB45309, 0xFF8B5CF6, 0xFF64748B).map(::Color)
        for (isDark in listOf(false, true)) {
            for (sizeDp in listOf(24f, 40f, 140f)) {
                val looks = listOf(look("goat", null, isDark), look("goat", violet, isDark), look("bean", accents[0], isDark), look("star", accents[1], isDark), look("cat", null, isDark))
                sheet("states-${sizeDp.toInt()}", isDark, sizeDp * 1.3f, looks.map { look ->
                    val paint = paint(look, sizeDp)
                    BotFaceState.entries.map { Cell(paint, checkNotNull(BotFaceLibrary.rest(look.rig, it)), sizeDp) }
                })
            }
            sheet("shapes", isDark, 100f, botFaceShapes.keys.chunked(4).mapIndexed { y, shapes ->
                shapes.mapIndexed { x, shape -> Cell(paint(look(shape, accents[(x + y) % accents.size], isDark), 80f), checkNotNull(BotFaceLibrary.rest(shape, BotFaceState.IDLE)), 80f) }
            })
        }
    }

    /** One picture every [everyMs], from a face that is `state` from the start. */
    private fun strip(rig: String, state: BotFaceState, count: Int, everyMs: Int, input: BotFaceEngine.(ms: Int) -> Unit = {}): List<BotFacePicture> =
        checkNotNull(BotFaceLibrary.open(rig, "sheet", 96f, state)).use { engine ->
            List(count) {
                repeat(everyMs / 20) { i -> engine.input(it * everyMs + i * 20); engine.step(20.0) }
                BotFacePicture().apply { load(engine.frame()) }
            }
        }

    @Test fun movesFrameByFrame() {
        for (isDark in listOf(false, true)) {
            val strips = listOf(
                "goat" to strip("goat", BotFaceState.IDLE, 48, 100),
                "goat" to strip("goat", BotFaceState.WORKING, 48, 100),
                "goat" to strip("goat", BotFaceState.FINISHED, 48, 60),
                "goat" to strip("goat", BotFaceState.FAILED, 48, 60),
                "goat" to strip("goat", BotFaceState.IDLE, 48, 60) { ms ->
                    if (ms == 200) dragStart()
                    if (ms in 200..1_000) dragBy(4f, .5f, 20)
                    if (ms == 1_020) dragEnd()
                },
                "bean" to strip("bean", BotFaceState.FINISHED, 48, 60),
            )
            sheet("moves", isDark, 96f, strips.flatMap { (rig, pictures) ->
                val paint = paint(look(rig, if (rig == "goat") null else Color(0xFF2F7D5B), isDark), 72f)
                pictures.map { Cell(paint, it, 72f) }.chunked(16)
            })
        }
    }
}
