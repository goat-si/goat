package expo.modules.goatandroidupdater

import android.content.Context
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.pm.PackageInfoCompat
import java.io.File
import java.security.MessageDigest

data class ApkPackageIdentity(
  val packageName: String,
  val longVersionCode: Long,
  val signingCertSha256Digests: Set<String>,
)

interface ApkPackageInspector {
  fun inspectInstalledApp(context: Context): ApkPackageIdentity?
  fun inspectArchive(context: Context, apkFile: File): ApkPackageIdentity?
}

object AndroidApkPackageInspector : ApkPackageInspector {
  @Suppress("DEPRECATION")
  override fun inspectInstalledApp(context: Context): ApkPackageIdentity? {
    val pm = context.packageManager
    val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
      PackageManager.GET_SIGNING_CERTIFICATES
    } else {
      PackageManager.GET_SIGNATURES
    }
    val info = try {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        pm.getPackageInfo(context.packageName, PackageManager.PackageInfoFlags.of(flags.toLong()))
      } else {
        pm.getPackageInfo(context.packageName, flags)
      }
    } catch (_: PackageManager.NameNotFoundException) {
      return null
    }
    return toIdentity(info)
  }

  @Suppress("DEPRECATION")
  override fun inspectArchive(context: Context, apkFile: File): ApkPackageIdentity? {
    val pm = context.packageManager
    val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
      PackageManager.GET_SIGNING_CERTIFICATES
    } else {
      PackageManager.GET_SIGNATURES
    }
    val info = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      pm.getPackageArchiveInfo(
        apkFile.absolutePath,
        PackageManager.PackageInfoFlags.of(flags.toLong()),
      )
    } else {
      pm.getPackageArchiveInfo(apkFile.absolutePath, flags)
    } ?: return null
    return toIdentity(info)
  }

  @Suppress("DEPRECATION")
  private fun toIdentity(info: PackageInfo): ApkPackageIdentity? {
    val pkgName = info.packageName ?: return null
    val certDigests = mutableSetOf<String>()
    val signatures = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
      val signingInfo = info.signingInfo
      when {
        signingInfo == null -> emptyArray()
        signingInfo.hasMultipleSigners() -> signingInfo.apkContentsSigners ?: emptyArray()
        else -> signingInfo.signingCertificateHistory ?: emptyArray()
      }
    } else {
      info.signatures ?: emptyArray()
    }
    for (signature in signatures) {
      val digest = MessageDigest.getInstance("SHA-256").digest(signature.toByteArray())
      certDigests.add(Sha256Verifier.bytesToHex(digest))
    }
    return ApkPackageIdentity(
      packageName = pkgName,
      longVersionCode = PackageInfoCompat.getLongVersionCode(info),
      signingCertSha256Digests = certDigests,
    )
  }
}

object ApkSignatureVerifier {
  /**
   * Verifies that the downloaded APK belongs to this app's packageName, strictly upgrades the installed
   * longVersionCode (blocking downgrade/replay), and shares a signing certificate with the installed app.
   */
  fun verifyArchiveMatchesInstalledApp(
    context: Context,
    apkFile: File,
    inspector: ApkPackageInspector = AndroidApkPackageInspector,
  ) {
    val installed = inspector.inspectInstalledApp(context)
      ?: throw UpdaterException("PACKAGE_VERIFY_FAILED", "Could not read installed app identity.")
    val archive = inspector.inspectArchive(context, apkFile)
      ?: throw UpdaterException("INVALID_APK", "Downloaded file is not a valid Android package.")

    if (archive.packageName != installed.packageName) {
      throw UpdaterException(
        "PACKAGE_MISMATCH",
        "Downloaded APK package (${archive.packageName}) does not match installed app (${installed.packageName}).",
      )
    }
    if (archive.longVersionCode <= installed.longVersionCode) {
      throw UpdaterException(
        "VERSION_DOWNGRADE",
        "Downloaded APK versionCode (${archive.longVersionCode}) is not newer than " +
          "installed (${installed.longVersionCode}).",
      )
    }
    if (installed.signingCertSha256Digests.isEmpty() || archive.signingCertSha256Digests.isEmpty()) {
      throw UpdaterException(
        "SIGNATURE_MISMATCH",
        "Could not read signing certificate for APK verification.",
      )
    }
    val certMatches = installed.signingCertSha256Digests.any { installedCert ->
      archive.signingCertSha256Digests.any { archiveCert ->
        Sha256Verifier.digestsEqual(archiveCert, installedCert)
      }
    }
    if (!certMatches) {
      throw UpdaterException(
        "SIGNATURE_MISMATCH",
        "Downloaded APK signing certificate does not match the installed app.",
      )
    }
  }
}
