package expo.modules.goatreviewdiff

import android.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
class ReviewDiffAndroidParityTest {
  @Test
  fun parseColorSupportsCssAlphaLastHex() {
    assertEquals(Color.argb(0x52, 0x3B, 0x9E, 0xFF), parseColorOrNull("#3B9EFF52"))
    assertEquals(Color.rgb(0x11, 0x22, 0x33), parseColor("#112233", Color.BLACK))
    assertEquals(Color.BLACK, parseColor("not-a-color", Color.BLACK))
    assertNull(parseColorOrNull("invalid"))
  }

  @Test
  fun parseRowsReturnsNullOnMalformedJsonAndEmptyListOnEmptyArray() {
    assertNull(parseRows("{not-an-array"))
    assertTrue(parseRows("[]")!!.isEmpty())
  }
}
