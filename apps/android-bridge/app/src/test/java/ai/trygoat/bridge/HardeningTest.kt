package ai.trygoat.bridge

import android.app.ApplicationExitInfo
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import androidx.test.core.app.ApplicationProvider
import ai.trygoat.bridge.access.BitmapImage
import ai.trygoat.bridge.access.Bounds
import ai.trygoat.bridge.access.DeviceControlAccessibilityService
import ai.trygoat.bridge.diag.ExitCause
import ai.trygoat.bridge.diag.ExitDiagnosis
import ai.trygoat.bridge.diag.ExitRecord
import ai.trygoat.bridge.notify.NotificationBridgeService
import ai.trygoat.bridge.security.SensitiveClipboard
import ai.trygoat.bridge.service.BootReceiver
import ai.trygoat.bridge.service.DeviceBridgeForegroundService
import ai.trygoat.bridge.ui.MainActivity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.xmlpull.v1.XmlPullParser

@RunWith(RobolectricTestRunner::class)
class HardeningTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()

    @Test
    fun onlyAndroidCanReachTheServices() {
        val flags = PackageManager.GET_SERVICES or PackageManager.GET_RECEIVERS or PackageManager.GET_PERMISSIONS or PackageManager.GET_META_DATA
        val info = context.packageManager.getPackageInfo(context.packageName, flags)
        val services = info.services!!.associateBy { it.name }
        assertEquals("android.permission.BIND_ACCESSIBILITY_SERVICE", services[DeviceControlAccessibilityService::class.java.name]!!.permission)
        assertEquals("android.permission.BIND_NOTIFICATION_LISTENER_SERVICE", services[NotificationBridgeService::class.java.name]!!.permission)
        val link = services[DeviceBridgeForegroundService::class.java.name]!!
        assertFalse(link.exported)
        assertEquals(ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE, link.foregroundServiceType)
        assertFalse(info.receivers!!.single { it.name == BootReceiver::class.java.name }.exported)
        assertFalse("android.permission.SYSTEM_ALERT_WINDOW" in info.requestedPermissions!!)
        assertFalse("android.permission.QUERY_ALL_PACKAGES" in info.requestedPermissions!!)
        assertEquals(0, info.applicationInfo!!.flags and android.content.pm.ApplicationInfo.FLAG_ALLOW_BACKUP)
    }

    @Test
    fun theAccessibilityServiceIsDeclaredAsATool() {
        val parser = context.resources.getXml(R.xml.accessibility_service_config)
        while (parser.next() != XmlPullParser.START_TAG) Unit
        val namespace = "http://schemas.android.com/apk/res/android"
        assertTrue(parser.getAttributeBooleanValue(namespace, "isAccessibilityTool", false))
        assertTrue(parser.getAttributeBooleanValue(namespace, "canTakeScreenshot", false))
    }

    @Test
    @Config(application = BridgeApplication::class)
    fun coveredTouchesAreIgnored() {
        // Android grants this one at install. Robolectric does not.
        shadowOf(ApplicationProvider.getApplicationContext<BridgeApplication>()).grantPermissions("android.permission.HIDE_OVERLAY_WINDOWS")
        val activity = Robolectric.buildActivity(MainActivity::class.java).create().get()
        assertTrue(activity.window.decorView.filterTouchesWhenObscured)
    }

    @Test
    fun copiesAreMarkedAndAPastedCodeIsRemoved() {
        val clipboard = context.getSystemService(ClipboardManager::class.java)
        SensitiveClipboard.copy(context, "id", "value")
        assertTrue(clipboard.primaryClipDescription!!.extras.getBoolean("android.content.extra.IS_SENSITIVE"))
        assertNull(SensitiveClipboard.take(context) { false })
        assertTrue("a refused text stays", clipboard.hasPrimaryClip())
        assertEquals("value", SensitiveClipboard.take(context) { true })
        assertFalse(clipboard.hasPrimaryClip())
    }

    @Test
    fun theLastUnseenStopIsExplained() {
        val now = 100_000_000L
        fun record(reason: Int, at: Long, status: Int = 0) = ExitRecord(reason, status, at)
        val killed = record(ApplicationExitInfo.REASON_SIGNALED, now - 10, status = 9)
        val updated = record(ApplicationExitInfo.REASON_PACKAGE_UPDATED, now - 5)
        val stopped = record(ApplicationExitInfo.REASON_USER_REQUESTED, now - 20)
        assertEquals(ExitCause.STOPPED_BY_SYSTEM, ExitDiagnosis.classify(listOf(stopped, killed, updated), 0, now)?.first)
        assertEquals(ExitCause.STOPPED_BY_PERSON, ExitDiagnosis.classify(listOf(stopped), 0, now)?.first)
        assertNull(ExitDiagnosis.classify(listOf(killed), now - 10, now))
        assertNull(ExitDiagnosis.classify(listOf(record(ApplicationExitInfo.REASON_CRASH, 0)), 0, now))
    }

    @Test
    fun hiddenAreasAreBlackInThePicture() {
        val bitmap = Bitmap.createBitmap(200, 200, Bitmap.Config.ARGB_8888).apply { eraseColor(Color.WHITE) }
        val image = BitmapImage(bitmap)
        assertFalse(image.isBlank())
        val jpeg = image.toJpeg(listOf(Bounds(0, 0, 100, 200)), 1_000_000)!!
        val decoded = BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size)
        assertTrue(Color.red(decoded.getPixel(40, 100)) < 10)
        assertTrue(Color.red(decoded.getPixel(160, 100)) > 245)
        assertNull(image.toJpeg(emptyList(), 10))
        assertTrue(BitmapImage(Bitmap.createBitmap(200, 200, Bitmap.Config.ARGB_8888).apply { eraseColor(Color.BLACK) }).isBlank())
    }
}

