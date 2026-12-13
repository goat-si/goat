package expo.modules.goatandroidupdater

import android.app.Application
import android.content.Context
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.net.SocketException
import java.net.URI
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

private data class StubHttpResponse(
  val statusCode: Int,
  val body: ByteArray = ByteArray(0),
  val headers: Map<String, String> = emptyMap(),
)

private class LocalStubHttpServer {
  private val routes = ConcurrentHashMap<String, StubHttpResponse>()
  private val socket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
  private val executor = Executors.newCachedThreadPool()
  @Volatile
  private var running = true

  val port: Int
    get() = socket.localPort

  fun start() {
    executor.execute {
      while (running) {
        val client = try {
          socket.accept()
        } catch (_: SocketException) {
          break
        }
        executor.execute {
          client.use { conn ->
            val reader = BufferedReader(InputStreamReader(conn.getInputStream(), Charsets.ISO_8859_1))
            val requestLine = reader.readLine() ?: return@use
            while (true) {
              val header = reader.readLine()
              if (header.isNullOrEmpty()) break
            }
            val path = requestLine.split(' ').getOrNull(1) ?: "/"
            val response = routes[path] ?: StubHttpResponse(404)
            val reason = when (response.statusCode) {
              200 -> "OK"
              302 -> "Found"
              else -> "Error"
            }
            val head = StringBuilder()
              .append("HTTP/1.1 ").append(response.statusCode).append(' ').append(reason).append("\r\n")
              .append("Content-Length: ").append(response.body.size).append("\r\n")
              .append("Connection: close\r\n")
            for ((key, value) in response.headers) {
              head.append(key).append(": ").append(value).append("\r\n")
            }
            head.append("\r\n")
            val out = conn.getOutputStream()
            out.write(head.toString().toByteArray(Charsets.ISO_8859_1))
            if (response.body.isNotEmpty()) out.write(response.body)
            out.flush()
          }
        }
      }
    }
  }

  fun route(path: String, response: StubHttpResponse) {
    routes[path] = response
  }

  fun stop() {
    running = false
    socket.close()
    executor.shutdownNow()
  }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], manifest = Config.NONE)
class ApkDownloadManagerTest {
  private lateinit var context: Application
  private lateinit var server: LocalStubHttpServer

  private val validCert = "6eb7a5433863cbb3982832b2b7579de400813a096e93bcd86f77eaa50c130e20"
  private val otherCert = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
  private val apkName = "goat2-android-beta-20261213.4-arm64-v8a.apk"

  private val loopbackValidator = object : ApkUrlValidator {
    override fun validateInitialUrl(rawUrl: String): URI = URI(rawUrl)
    override fun validateRedirectUrl(currentUri: URI, locationHeader: String): URI =
      currentUri.resolve(locationHeader)
  }

  private fun fakeInspector(
    installedPkg: String = "si.goat.goat2.mobile",
    installedCode: Long = 100L,
    installedCerts: Set<String> = setOf(validCert),
    archivePkg: String = "si.goat.goat2.mobile",
    archiveCode: Long = 101L,
    archiveCerts: Set<String> = setOf(validCert),
    archiveNull: Boolean = false,
  ) = object : ApkPackageInspector {
    override fun inspectInstalledApp(context: Context) =
      ApkPackageIdentity(installedPkg, installedCode, installedCerts)

    override fun inspectArchive(context: Context, apkFile: File): ApkPackageIdentity? =
      if (archiveNull) null else ApkPackageIdentity(archivePkg, archiveCode, archiveCerts)
  }

  private fun sha256Of(bytes: ByteArray): String =
    Sha256Verifier.bytesToHex(MessageDigest.getInstance("SHA-256").digest(bytes))

  @Before
  fun setUp() {
    context = RuntimeEnvironment.getApplication()
    server = LocalStubHttpServer()
    server.start()
  }

  @After
  fun tearDown() {
    server.stop()
  }

  private fun url(path: String) = "http://127.0.0.1:${server.port}$path"

  @Test
  fun downloadsVerifiesSha256AndSignatureAndEmitsProgress() {
    val payload = ByteArray(128 * 1024) { idx -> (idx % 251).toByte() }
    val digest = sha256Of(payload)

    server.route("/$apkName.sha256", StubHttpResponse(200, "$digest  $apkName\n".toByteArray(Charsets.UTF_8)))
    server.route("/$apkName", StubHttpResponse(302, headers = mapOf("Location" to "/cdn/$apkName")))
    server.route("/cdn/$apkName", StubHttpResponse(200, payload))

    val events = mutableListOf<DownloadProgressEvent>()
    val manager = ApkDownloadManager(
      urlValidator = loopbackValidator,
      packageInspector = fakeInspector(),
    )
    val result = manager.downloadAndVerify(
      context = context,
      apkUrl = url("/$apkName"),
      sha256Url = url("/$apkName.sha256"),
      fileName = apkName,
      onProgress = { events.add(it) },
    )

    assertEquals(apkName, result.fileName)
    assertEquals(digest, result.sha256)
    assertEquals(payload.size.toLong(), result.sizeBytes)
    assertTrue(events.any { it.phase == "downloading" })
    assertTrue(events.any { it.phase == "verifying" && it.progress == 1.0 })

    val finalFile = ApkDownloadManager.resolveContainedApkFile(context, apkName)
    assertTrue(finalFile.isFile)
    assertFalse(File(finalFile.parentFile, "$apkName.part").exists())
  }

  @Test
  fun failsClosedAndDeletesPartFileOnSha256Mismatch() {
    val payload = "corrupted-apk-bytes".toByteArray(Charsets.UTF_8)
    val wrongDigest = "0".repeat(64)

    server.route("/$apkName.sha256", StubHttpResponse(200, "$wrongDigest  $apkName\n".toByteArray(Charsets.UTF_8)))
    server.route("/$apkName", StubHttpResponse(200, payload))

    val manager = ApkDownloadManager(
      urlValidator = loopbackValidator,
      packageInspector = fakeInspector(),
    )
    val error = expectUpdaterError("SHA256_MISMATCH") {
      manager.downloadAndVerify(context, url("/$apkName"), url("/$apkName.sha256"), apkName)
    }
    assertTrue(error.message.contains("SHA-256"))

    val updatesDir = ApkDownloadManager.resolveUpdatesDir(context)
    assertEquals(0, updatesDir.listFiles()?.size ?: 0)
  }

  @Test
  fun failsClosedAndDeletesFileOnPackageMismatchDowngradeOrWrongCert() {
    val payload = "signed-apk-bytes".toByteArray(Charsets.UTF_8)
    val digest = sha256Of(payload)
    server.route("/$apkName.sha256", StubHttpResponse(200, "$digest  $apkName\n".toByteArray(Charsets.UTF_8)))
    server.route("/$apkName", StubHttpResponse(200, payload))

    val cases = listOf(
      "PACKAGE_MISMATCH" to fakeInspector(archivePkg = "com.evil.impostor"),
      "VERSION_DOWNGRADE" to fakeInspector(installedCode = 200L, archiveCode = 200L),
      "VERSION_DOWNGRADE" to fakeInspector(installedCode = 200L, archiveCode = 199L),
      "SIGNATURE_MISMATCH" to fakeInspector(archiveCerts = setOf(otherCert)),
      "INVALID_APK" to fakeInspector(archiveNull = true),
    )

    for ((expectedCode, inspector) in cases) {
      val manager = ApkDownloadManager(urlValidator = loopbackValidator, packageInspector = inspector)
      expectUpdaterError(expectedCode) {
        manager.downloadAndVerify(context, url("/$apkName"), url("/$apkName.sha256"), apkName)
      }
      val updatesDir = ApkDownloadManager.resolveUpdatesDir(context)
      assertEquals("Cache must be empty after $expectedCode", 0, updatesDir.listFiles()?.size ?: 0)
    }
  }

  @Test
  fun rejectsOversizedApkAndOversizedSidecarAndBadFilenames() {
    val payload = ByteArray(2048) { 1 }
    val digest = sha256Of(payload)
    server.route("/$apkName.sha256", StubHttpResponse(200, "$digest  $apkName\n".toByteArray(Charsets.UTF_8)))
    server.route("/$apkName", StubHttpResponse(200, payload))

    val smallApkManager = ApkDownloadManager(
      urlValidator = loopbackValidator,
      packageInspector = fakeInspector(),
      maxApkBytes = 512L,
    )
    expectUpdaterError("FILE_TOO_LARGE") {
      smallApkManager.downloadAndVerify(context, url("/$apkName"), url("/$apkName.sha256"), apkName)
    }

    val smallSidecarManager = ApkDownloadManager(
      urlValidator = loopbackValidator,
      packageInspector = fakeInspector(),
      maxSidecarBytes = 16,
    )
    expectUpdaterError("INVALID_SHA256") {
      smallSidecarManager.downloadAndVerify(context, url("/$apkName"), url("/$apkName.sha256"), apkName)
    }

    for (badName in listOf("../evil.apk", "sub/evil.apk", ".hidden.apk", "a..b.apk", "notapk.zip")) {
      expectUpdaterError("INVALID_FILENAME") {
        smallApkManager.downloadAndVerify(context, url("/$apkName"), url("/$apkName.sha256"), badName)
      }
    }
  }

  @Test
  fun rejectsExcessiveRedirectsAndNon200Status() {
    server.route("/loop", StubHttpResponse(302, headers = mapOf("Location" to "/loop")))
    server.route("/missing", StubHttpResponse(404))

    val manager = ApkDownloadManager(urlValidator = loopbackValidator, packageInspector = fakeInspector())
    expectUpdaterError("INVALID_REDIRECT") {
      manager.downloadAndVerify(context, url("/$apkName"), url("/loop"), apkName)
    }
    expectUpdaterError("HTTP_ERROR") {
      manager.downloadAndVerify(context, url("/$apkName"), url("/missing"), apkName)
    }
  }

  private fun expectUpdaterError(expectedCode: String, block: () -> Unit): UpdaterException {
    try {
      block()
      fail("Expected UpdaterException($expectedCode)")
      throw AssertionError("unreachable")
    } catch (error: UpdaterException) {
      assertEquals(expectedCode, error.code)
      return error
    }
  }
}
