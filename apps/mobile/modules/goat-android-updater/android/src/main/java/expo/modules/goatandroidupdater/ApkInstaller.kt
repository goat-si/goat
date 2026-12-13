package expo.modules.goatandroidupdater

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import java.io.File
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

enum class ApkInstallStatus(val wireValue: String) {
  LAUNCHED("launched"),
  PERMISSION_REQUIRED("permission_required"),
}

interface ApkFileUriResolver {
  fun getUriForFile(context: Context, authority: String, file: File): Uri
}

object DefaultApkFileUriResolver : ApkFileUriResolver {
  override fun getUriForFile(context: Context, authority: String, file: File): Uri {
    return FileProvider.getUriForFile(context, authority, file)
  }
}

class ApkInstaller(
  private val packageInspector: ApkPackageInspector = AndroidApkPackageInspector,
  private val uriResolver: ApkFileUriResolver = DefaultApkFileUriResolver,
  private val operationLock: ReentrantLock = ReentrantLock(),
) {
  companion object {
    const val APK_MIME_TYPE = "application/vnd.android.package-archive"
    const val FILE_PROVIDER_SUFFIX = ".goatupdater.fileprovider"
  }

  fun canRequestPackageInstalls(context: Context): Boolean {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return true
    return context.packageManager.canRequestPackageInstalls()
  }

  fun openUnknownSourcesSettings(context: Context): Boolean {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return true
    val intent = Intent(
      Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
      Uri.parse("package:${context.packageName}"),
    ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    return try {
      context.startActivity(intent)
      true
    } catch (_: ActivityNotFoundException) {
      false
    }
  }

  /**
   * Re-verifies path containment, SHA-256 digest, and APK package/signing identity right before
   * handing the APK to Android's package installer (TOCTOU defense).
   */
  fun installVerifiedApk(
    context: Context,
    fileName: String,
    expectedSha256: String,
  ): ApkInstallStatus = operationLock.withLock {
    if (!Sha256Verifier.isValidHexDigest(expectedSha256)) {
      throw UpdaterException("INVALID_SHA256", "Expected SHA-256 digest is malformed.")
    }
    val apkFile = ApkDownloadManager.resolveContainedApkFile(context, fileName)
    if (!apkFile.isFile) {
      throw UpdaterException("FILE_NOT_FOUND", "Verified APK file is missing from cache.")
    }
    if (!Sha256Verifier.verifyFileSha256(apkFile, expectedSha256)) {
      apkFile.delete()
      throw UpdaterException(
        "SHA256_MISMATCH",
        "Cached APK failed SHA-256 re-verification before install and was deleted.",
      )
    }
    var archiveVerified = false
    try {
      ApkSignatureVerifier.verifyArchiveMatchesInstalledApp(context, apkFile, packageInspector)
      archiveVerified = true
    } finally {
      if (!archiveVerified) apkFile.delete()
    }

    if (!canRequestPackageInstalls(context)) {
      return@withLock ApkInstallStatus.PERMISSION_REQUIRED
    }

    val authority = "${context.packageName}$FILE_PROVIDER_SUFFIX"
    val contentUri = uriResolver.getUriForFile(context, authority, apkFile)
    val installIntent = Intent(Intent.ACTION_VIEW).apply {
      setDataAndType(contentUri, APK_MIME_TYPE)
      addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    try {
      context.startActivity(installIntent)
    } catch (error: ActivityNotFoundException) {
      throw UpdaterException(
        "INSTALLER_UNAVAILABLE",
        "Android package installer activity could not be launched.",
        error,
      )
    }
    ApkInstallStatus.LAUNCHED
  }
}
