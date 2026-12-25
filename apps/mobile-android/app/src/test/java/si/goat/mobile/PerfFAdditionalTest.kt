package si.goat.mobile

import si.goat.mobile.testsupport.mainSource
import android.graphics.Bitmap
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.features.bots.LiveBotRosterFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.botPlainLine
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.media.studio.MediaDiskLruCache
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.media.studio.botAvatarBitmapCacheKey
import si.goat.mobile.features.media.studio.decodeBoundedAndroidBitmapFromFile
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.media.DecodedMedia
import si.goat.mobile.features.richcontent.media.LocalMediaDecodeDispatcher
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.richcontent.media.loadAndDecodeMedia
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.liveview.overlay.decodeBase64Strict
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import java.io.ByteArrayOutputStream
import java.io.File
import java.time.Duration
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class PerfFAdditionalTest {
    @Test
    fun perfF_7_mediaStudioDrawPhaseShimmerAndOnStopPollPause() {
        val tilesSrc = mainSource("features/media/studio/MediaStudioTiles.kt")
        assertTrue(
            "MediaStudioTiles shimmer must read animated alpha in draw phase (drawBehind / graphicsLayer)",
            tilesSrc.contains("drawBehind"),
        )
        assertFalse(
            "MediaStudioTiles must not return raw Float from rememberShimmerAlpha() and recompose on every frame",
            tilesSrc.contains("private fun rememberShimmerAlpha(): Float"),
        )

        val screenSrc = mainSource("features/media/studio/MediaStudioScreen.kt")
        assertTrue(
            "MediaStudioScreen polling must pause on ON_STOP via repeatOnLifecycle(Lifecycle.State.STARTED)",
            screenSrc.contains("repeatOnLifecycle(Lifecycle.State.STARTED)"),
        )
    }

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
