package si.goat.mobile.core

import java.io.ByteArrayInputStream
import javax.imageio.ImageIO
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test

class PreviewBotCreationTest {
    @Test fun generatedAndUploadedPreviewImagesCanBeRead() {
        val preview = PreviewBotCreation()
        val generated = preview.image(preview.generate("A helper"))
        val bitmap = ImageIO.read(ByteArrayInputStream(generated))
        assertNotNull(bitmap)
        assertEquals(96, bitmap.width)
        assertEquals(96, bitmap.height)
        val uploaded = generated
        assertArrayEquals(uploaded, preview.image(preview.upload(uploaded, "image/png")))
    }

    @Test(expected = IllegalArgumentException::class)
    fun malformedUploadIsRejected() {
        PreviewBotCreation().upload(byteArrayOf(1, 2, 3), "image/png")
    }

    @Test(expected = IllegalArgumentException::class)
    fun emptyUploadIsRejected() {
        PreviewBotCreation().upload(byteArrayOf(), "image/png")
    }
}
