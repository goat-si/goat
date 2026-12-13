package expo.modules.goatandroidupdater

import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.io.File
import java.security.MessageDigest

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [24, 26, 33, 36], manifest = Config.NONE)
class ApkInstallerTest {
  private lateinit var context: Application
  private val apkName = "goat2-android-beta-20261213.4-arm64-v8a.apk"
  private val validCert = "6eb7a5433863cbb3982832b2b7579de400813a096e93bcd86f77eaa50c130e20"

  private val fakeInspector = object : ApkPackageInspector {
    override fun inspectInstalledApp(context: Context) =
      ApkPackageIdentity(context.packageName, 100L, setOf(validCert))

    override fun inspectArchive(context: Context, apkFile: File) =
      ApkPackageIdentity(context.packageName, 101L, setOf(validCert))
  }

  private val fakeUriResolver = object : ApkFileUriResolver {
    override fun getUriForFile(context: Context, authority: String, file: File): Uri =
      Uri.parse("content://$authority/goat_apk_updates/${file.name}")
  }

  @Before
  fun setUp() {
    context = RuntimeEnvironment.getApplication()
    ApkDownloadManager.resolveUpdatesDir(context).listFiles()?.forEach { it.delete() }
  }

  private fun writeCachedApk(bytes: ByteArray): Pair<File, String> {
    val file = ApkDownloadManager.resolveContainedApkFile(context, apkName)
    file.writeBytes(bytes)
    val digest = Sha256Verifier.bytesToHex(MessageDigest.getInstance("SHA-256").digest(bytes))
    return Pair(file, digest)
  }

  @Test
  fun launchesActionViewWithFileProviderUriWhenPermittedAndDigestMatches() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      shadowOf(context.packageManager).setCanRequestPackageInstalls(true)
    }
    val (_, digest) = writeCachedApk("verified-apk-content".toByteArray(Charsets.UTF_8))
    val installer = ApkInstaller(packageInspector = fakeInspector, uriResolver = fakeUriResolver)

    val status = installer.installVerifiedApk(context, apkName, digest)
    assertEquals(ApkInstallStatus.LAUNCHED, status)

    val intent = shadowOf(context).nextStartedActivity
    assertEquals(Intent.ACTION_VIEW, intent.action)
    assertEquals(ApkInstaller.APK_MIME_TYPE, intent.type)
    assertEquals(
      "content://${context.packageName}${ApkInstaller.FILE_PROVIDER_SUFFIX}/goat_apk_updates/$apkName",
      intent.data.toString(),
    )
    assertTrue(intent.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)
    assertTrue(intent.flags and Intent.FLAG_ACTIVITY_NEW_TASK != 0)
  }

  @Test
  fun returnsPermissionRequiredOnApi26PlusWithoutUnknownSourcesPermission() {
    val (_, digest) = writeCachedApk("verified-apk-content".toByteArray(Charsets.UTF_8))
    val installer = ApkInstaller(packageInspector = fakeInspector, uriResolver = fakeUriResolver)

    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      shadowOf(context.packageManager).setCanRequestPackageInstalls(false)
      val status = installer.installVerifiedApk(context, apkName, digest)
      assertEquals(ApkInstallStatus.PERMISSION_REQUIRED, status)
      assertNull(shadowOf(context).nextStartedActivity)

      assertTrue(installer.openUnknownSourcesSettings(context))
      val settingsIntent = shadowOf(context).nextStartedActivity
      assertEquals(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, settingsIntent.action)
      assertEquals("package:${context.packageName}", settingsIntent.data.toString())
    } else {
      assertTrue(installer.canRequestPackageInstalls(context))
      assertTrue(installer.openUnknownSourcesSettings(context))
    }
  }

  @Test
  fun detectsToctouTamperingDeletesApkAndNeverLaunchesInstaller() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      shadowOf(context.packageManager).setCanRequestPackageInstalls(true)
    }
    val (file, originalDigest) = writeCachedApk("original-apk-bytes".toByteArray(Charsets.UTF_8))
    // Simulate post-download tampering on disk before user taps Install.
    file.writeBytes("tampered-apk-bytes".toByteArray(Charsets.UTF_8))

    val installer = ApkInstaller(packageInspector = fakeInspector, uriResolver = fakeUriResolver)
    try {
      installer.installVerifiedApk(context, apkName, originalDigest)
      fail("Expected SHA256_MISMATCH on tampered APK")
    } catch (error: UpdaterException) {
      assertEquals("SHA256_MISMATCH", error.code)
    }

    assertFalse("Tampered APK must be deleted immediately", file.exists())
    assertNull(shadowOf(context).nextStartedActivity)
  }

  @Test
  fun rejectsPathTraversalAndMalformedExpectedDigest() {
    val installer = ApkInstaller(packageInspector = fakeInspector, uriResolver = fakeUriResolver)
    val (_, digest) = writeCachedApk("valid".toByteArray(Charsets.UTF_8))

    try {
      installer.installVerifiedApk(context, "../outside.apk", digest)
      fail("Expected INVALID_FILENAME")
    } catch (error: UpdaterException) {
      assertEquals("INVALID_FILENAME", error.code)
    }

    try {
      installer.installVerifiedApk(context, apkName, "not-a-valid-sha256")
      fail("Expected INVALID_SHA256")
    } catch (error: UpdaterException) {
      assertEquals("INVALID_SHA256", error.code)
    }
  }
}
