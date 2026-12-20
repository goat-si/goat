package si.goat.mobile.core

import java.nio.ByteBuffer
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.preview.PreviewBotCreation

class PreviewBotCreationTest {
    @Test fun generatedAndUploadedPreviewImagesCanBeRead() {
        val preview = PreviewBotCreation()
        val generated = preview.image(preview.generate("A helper"))
        assertArrayEquals(byteArrayOf(-119, 80, 78, 71, 13, 10, 26, 10), generated.copyOfRange(0, 8))
        assertEquals(96, ByteBuffer.wrap(generated, 16, 4).int)
        assertEquals(96, ByteBuffer.wrap(generated, 20, 4).int)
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
