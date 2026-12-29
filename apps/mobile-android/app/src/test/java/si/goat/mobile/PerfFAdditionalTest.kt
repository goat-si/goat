package si.goat.mobile

import si.goat.mobile.testsupport.mainSource
import kotlinx.coroutines.ExperimentalCoroutinesApi
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.liveview.overlay.decodeBase64Strict

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class PerfFAdditionalTest {
    @Test
    fun perfF_8_decodeBase64StrictHoistsLookupTable() {
        val waveSrc = mainSource("features/liveview/overlay/LiveWave11FServices.kt")
        val fnBody = waveSrc.substringAfter("fun decodeBase64Strict(").substringBefore("private class LiveWave11FThreadServices")
        assertFalse(
            "decodeBase64Strict must not allocate IntArray(128) on every preview frame",
            fnBody.contains("IntArray(128)"),
        )
        assertArrayEquals("hello world".toByteArray(), decodeBase64Strict("aGVsbG8gd29ybGQ="))
        assertArrayEquals("hello world".toByteArray(), decodeBase64Strict(" aGVs\nbG8g d29ybGQ= "))
        assertArrayEquals(byteArrayOf(0xFB.toByte(), 0xFF.toByte(), 0xBF.toByte()), decodeBase64Strict("-_-_"))
        assertNull(decodeBase64Strict(""))
        assertNull(decodeBase64Strict("abcde"))
        assertNull(decodeBase64Strict("!!!!"))
    }
}
