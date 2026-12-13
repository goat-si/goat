package expo.modules.goatandroidupdater

import android.content.Context
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URI
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

data class DownloadProgressEvent(
  val downloadedBytes: Long,
  val totalBytes: Long,
  val progress: Double,
  val phase: String,
)

data class VerifiedApkDownload(
  val fileName: String,
  val sha256: String,
  val sizeBytes: Long,
)

class ApkDownloadManager(
  private val urlValidator: ApkUrlValidator = GitHubReleaseUrlValidator,
  private val packageInspector: ApkPackageInspector = AndroidApkPackageInspector,
  private val maxApkBytes: Long = DEFAULT_MAX_APK_BYTES,
  private val maxSidecarBytes: Int = DEFAULT_MAX_SIDECAR_BYTES,
  private val connectTimeoutMs: Int = DEFAULT_CONNECT_TIMEOUT_MS,
  private val readTimeoutMs: Int = DEFAULT_READ_TIMEOUT_MS,
  internal val operationLock: ReentrantLock = ReentrantLock(),
) {
  companion object {
    const val UPDATES_CACHE_DIR = "goat-apk-updates"
    const val DEFAULT_MAX_APK_BYTES = 512L * 1024L * 1024L
    const val DEFAULT_MAX_SIDECAR_BYTES = 16 * 1024
    private const val DEFAULT_CONNECT_TIMEOUT_MS = 15_000
    private const val DEFAULT_READ_TIMEOUT_MS = 30_000
    private const val MAX_REDIRECTS = 5
    private const val STREAM_BUFFER_SIZE = 64 * 1024
    private const val PROGRESS_INTERVAL_MS = 100L
    private val SAFE_APK_NAME_PATTERN = Regex("^[A-Za-z0-9][A-Za-z0-9._-]*\\.apk$")

    fun validateSafeApkFileName(fileName: String): String {
      if (!SAFE_APK_NAME_PATTERN.matches(fileName) || fileName.contains("..")) {
        throw UpdaterException("INVALID_FILENAME", "APK file name is invalid: $fileName")
      }
      return fileName
    }

    fun resolveUpdatesDir(context: Context): File {
      val dir = File(context.cacheDir, UPDATES_CACHE_DIR)
      if (!dir.exists() && !dir.mkdirs()) {
        throw UpdaterException("STORAGE_ERROR", "Could not create APK update cache directory.")
      }
      return dir.canonicalFile
    }

    fun resolveContainedApkFile(context: Context, fileName: String): File {
      val safeName = validateSafeApkFileName(fileName)
      val updatesDir = resolveUpdatesDir(context)
      val candidate = File(updatesDir, safeName).canonicalFile
      if (candidate.parentFile != updatesDir) {
        throw UpdaterException("INVALID_FILENAME", "APK file escaped the update cache directory.")
      }
      return candidate
    }
  }

  private val cancelled = AtomicBoolean(false)

  fun cancelActiveDownload() {
    cancelled.set(true)
  }

  fun clearCachedUpdates(context: Context) {
    operationLock.withLock {
      val dir = File(context.cacheDir, UPDATES_CACHE_DIR)
      if (!dir.exists()) return
      dir.listFiles()?.forEach { child ->
        if (child.isFile) child.delete()
      }
    }
  }

  fun downloadAndVerify(
    context: Context,
    apkUrl: String,
    sha256Url: String,
    fileName: String,
    onProgress: (DownloadProgressEvent) -> Unit = {},
  ): VerifiedApkDownload = operationLock.withLock {
    cancelled.set(false)
    val safeName = validateSafeApkFileName(fileName)
    val validatedApkUri = urlValidator.validateInitialUrl(apkUrl)
    val validatedShaUri = urlValidator.validateInitialUrl(sha256Url)

    val updatesDir = resolveUpdatesDir(context)
    cleanStaleCacheFiles(updatesDir)

    val partFile = File(updatesDir, "$safeName.part")
    val finalFile = File(updatesDir, safeName)
    var success = false

    try {
      val expectedSha256 = fetchExpectedSha256(validatedShaUri, safeName)
      onProgress(DownloadProgressEvent(0L, -1L, 0.0, "downloading"))

      val (actualSha256, writtenBytes) = streamApkWithSha256(validatedApkUri, partFile, onProgress)
      onProgress(DownloadProgressEvent(writtenBytes, writtenBytes, 1.0, "verifying"))

      if (!Sha256Verifier.digestsEqual(actualSha256, expectedSha256)) {
        throw UpdaterException(
          "SHA256_MISMATCH",
          "Downloaded APK failed SHA-256 verification and was deleted.",
        )
      }

      ApkSignatureVerifier.verifyArchiveMatchesInstalledApp(context, partFile, packageInspector)

      if (finalFile.exists() && !finalFile.delete()) {
        throw UpdaterException("STORAGE_ERROR", "Could not replace previous cached APK.")
      }
      if (!partFile.renameTo(finalFile)) {
        throw UpdaterException("STORAGE_ERROR", "Could not finalize verified APK file.")
      }
      success = true
      VerifiedApkDownload(fileName = safeName, sha256 = actualSha256, sizeBytes = writtenBytes)
    } finally {
      if (!success) {
        partFile.delete()
        finalFile.delete()
      }
    }
  }

  private fun cleanStaleCacheFiles(updatesDir: File) {
    updatesDir.listFiles()?.forEach { file ->
      if (file.isFile && (file.name.endsWith(".part") || file.name.endsWith(".apk"))) {
        file.delete()
      }
    }
  }

  private fun fetchExpectedSha256(shaUri: URI, expectedFileName: String): String {
    checkCancelled()
    val conn = openValidatedConnection(shaUri)
    try {
      val declaredLength = conn.contentLengthLong
      if (declaredLength > maxSidecarBytes.toLong()) {
        throw UpdaterException("INVALID_SHA256", "SHA-256 checksum file exceeds size limit.")
      }
      val out = ByteArrayOutputStream()
      val buffer = ByteArray(4096)
      conn.inputStream.use { input ->
        while (true) {
          checkCancelled()
          val read = input.read(buffer)
          if (read <= 0) break
          if (out.size() + read > maxSidecarBytes) {
            throw UpdaterException("INVALID_SHA256", "SHA-256 checksum file exceeds size limit.")
          }
          out.write(buffer, 0, read)
        }
      }
      val text = out.toString(Charsets.UTF_8.name())
      return Sha256Verifier.parseSha256Sidecar(text, expectedFileName)
        ?: throw UpdaterException(
          "INVALID_SHA256",
          "SHA-256 sidecar is malformed or does not match $expectedFileName.",
        )
    } catch (error: IOException) {
      throw UpdaterException("NETWORK_ERROR", "Could not download SHA-256 checksum file.", error)
    } finally {
      conn.disconnect()
    }
  }

  private fun streamApkWithSha256(
    apkUri: URI,
    partFile: File,
    onProgress: (DownloadProgressEvent) -> Unit,
  ): Pair<String, Long> {
    checkCancelled()
    val conn = openValidatedConnection(apkUri)
    try {
      val totalBytes = conn.contentLengthLong
      if (totalBytes > maxApkBytes) {
        throw UpdaterException("FILE_TOO_LARGE", "APK exceeds maximum allowed download size.")
      }
      val digest = MessageDigest.getInstance("SHA-256")
      val buffer = ByteArray(STREAM_BUFFER_SIZE)
      var written = 0L
      var lastEmitMs = 0L

      conn.inputStream.use { input ->
        FileOutputStream(partFile).use { output ->
          while (true) {
            checkCancelled()
            val read = input.read(buffer)
            if (read <= 0) break
            written += read
            if (written > maxApkBytes) {
              throw UpdaterException("FILE_TOO_LARGE", "APK exceeded maximum allowed download size.")
            }
            digest.update(buffer, 0, read)
            output.write(buffer, 0, read)

            val nowMs = System.currentTimeMillis()
            if (nowMs - lastEmitMs >= PROGRESS_INTERVAL_MS) {
              lastEmitMs = nowMs
              val fraction = if (totalBytes > 0L) {
                (written.toDouble() / totalBytes.toDouble()).coerceIn(0.0, 1.0)
              } else {
                -1.0
              }
              onProgress(DownloadProgressEvent(written, totalBytes, fraction, "downloading"))
            }
          }
          output.fd.sync()
        }
      }
      if (written == 0L) {
        throw UpdaterException("NETWORK_ERROR", "Downloaded APK file is empty.")
      }
      return Pair(Sha256Verifier.bytesToHex(digest.digest()), written)
    } catch (error: IOException) {
      throw UpdaterException("NETWORK_ERROR", "APK download failed.", error)
    } finally {
      conn.disconnect()
    }
  }

  private fun openValidatedConnection(initialUri: URI): HttpURLConnection {
    var currentUri = initialUri
    for (hop in 0..MAX_REDIRECTS) {
      checkCancelled()
      val connection = (currentUri.toURL().openConnection() as? HttpURLConnection)
        ?: throw UpdaterException("NETWORK_ERROR", "Expected HTTP connection for release download.")
      connection.instanceFollowRedirects = false
      connection.useCaches = false
      connection.connectTimeout = connectTimeoutMs
      connection.readTimeout = readTimeoutMs
      connection.setRequestProperty("User-Agent", "GOAT2-Android-Updater")
      connection.setRequestProperty("Accept", "application/octet-stream, text/plain")

      val status = try {
        connection.responseCode
      } catch (error: IOException) {
        connection.disconnect()
        throw UpdaterException("NETWORK_ERROR", "Could not reach release download server.", error)
      }

      if (status == HttpURLConnection.HTTP_OK) {
        return connection
      }
      if (status in listOf(301, 302, 303, 307, 308)) {
        val location = connection.getHeaderField("Location")
        connection.disconnect()
        if (hop == MAX_REDIRECTS || location.isNullOrBlank()) {
          throw UpdaterException("INVALID_REDIRECT", "Too many or missing redirects during download.")
        }
        currentUri = urlValidator.validateRedirectUrl(currentUri, location)
        continue
      }
      connection.disconnect()
      throw UpdaterException("HTTP_ERROR", "Release server returned HTTP $status.")
    }
    throw UpdaterException("INVALID_REDIRECT", "Too many redirects during download.")
  }

  private fun checkCancelled() {
    if (cancelled.get()) {
      throw UpdaterException("CANCELLED", "APK download was cancelled.")
    }
  }
}
