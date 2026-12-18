package expo.modules.goatandroidupdater

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.pm.PackageInfoCompat
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.functions.Queues
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import si.goat.mobile.androidupdater.AbiSelector
import si.goat.mobile.androidupdater.ApkDownloadManager
import si.goat.mobile.androidupdater.ApkInstaller
import si.goat.mobile.androidupdater.UpdaterException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import java.util.concurrent.Executors
import java.util.concurrent.locks.ReentrantLock

class GoatAndroidUpdaterModule : Module() {
  private val operationLock = ReentrantLock()
  private val downloadManager = ApkDownloadManager(operationLock = operationLock)
  private val installer = ApkInstaller(operationLock = operationLock)
  private val executor = Executors.newSingleThreadExecutor()
  private val moduleScope = CoroutineScope(SupervisorJob() + executor.asCoroutineDispatcher())

  override fun definition() = ModuleDefinition {
    Name("GoatAndroidUpdater")

    Events("onDownloadProgress")

    Function("getDeviceInfo") {
      appContext.reactContext?.let { readDeviceInfo(it) }
    }

    Function("canRequestPackageInstalls") {
      val context = appContext.reactContext ?: return@Function false
      installer.canRequestPackageInstalls(context)
    }

    Function("cancelDownload") {
      downloadManager.cancelActiveDownload()
    }

    AsyncFunction("openUnknownSourcesSettings") {
      val context = appContext.reactContext ?: return@AsyncFunction false
      installer.openUnknownSourcesSettings(context)
    }.runOnQueue(Queues.MAIN)

    AsyncFunction("downloadAndVerifyApk") { apkUrl: String, sha256Url: String, fileName: String ->
      runDownloadAndVerify(apkUrl, sha256Url, fileName)
    }.runOnQueue(moduleScope)

    AsyncFunction("installVerifiedApk") { fileName: String, expectedSha256: String ->
      runInstallVerified(fileName, expectedSha256)
    }.runOnQueue(moduleScope)

    AsyncFunction("clearCachedUpdates") {
      val context = appContext.reactContext ?: return@AsyncFunction Unit
      downloadManager.clearCachedUpdates(context.applicationContext)
    }.runOnQueue(moduleScope)

    OnDestroy {
      downloadManager.cancelActiveDownload()
      executor.shutdown()
      moduleScope.cancel()
    }
  }

  private fun readDeviceInfo(context: Context): Map<String, Any> {
    val pm = context.packageManager
    val pkgInfo = try {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        pm.getPackageInfo(context.packageName, PackageManager.PackageInfoFlags.of(0L))
      } else {
        @Suppress("DEPRECATION")
        pm.getPackageInfo(context.packageName, 0)
      }
    } catch (_: PackageManager.NameNotFoundException) {
      null
    }
    return mapOf(
      "supportedAbis" to AbiSelector.getSupportedAbis(),
      "packageName" to context.packageName,
      "versionName" to (pkgInfo?.versionName ?: ""),
      "versionCode" to (pkgInfo?.let { PackageInfoCompat.getLongVersionCode(it) } ?: 0L),
      "canInstallPackages" to installer.canRequestPackageInstalls(context),
    )
  }

  private fun runDownloadAndVerify(
    apkUrl: String,
    sha256Url: String,
    fileName: String,
  ): Map<String, Any> {
    val context = appContext.reactContext
      ?: throw CodedException("NO_CONTEXT", "Android context is unavailable.", null)
    try {
      val result = downloadManager.downloadAndVerify(
        context = context.applicationContext,
        apkUrl = apkUrl,
        sha256Url = sha256Url,
        fileName = fileName,
      ) { event ->
        sendEvent(
          "onDownloadProgress",
          mapOf(
            "downloadedBytes" to event.downloadedBytes,
            "totalBytes" to event.totalBytes,
            "progress" to event.progress,
            "phase" to event.phase,
          ),
        )
      }
      return mapOf(
        "fileName" to result.fileName,
        "sha256" to result.sha256,
        "sizeBytes" to result.sizeBytes,
      )
    } catch (error: UpdaterException) {
      throw CodedException(error.code, error.message, error.cause)
    }
  }

  private fun runInstallVerified(fileName: String, expectedSha256: String): Map<String, String> {
    val context = appContext.reactContext
      ?: throw CodedException("NO_CONTEXT", "Android context is unavailable.", null)
    try {
      val status = installer.installVerifiedApk(
        context = context.applicationContext,
        fileName = fileName,
        expectedSha256 = expectedSha256,
      )
      return mapOf("status" to status.wireValue)
    } catch (error: UpdaterException) {
      throw CodedException(error.code, error.message, error.cause)
    }
  }
}
