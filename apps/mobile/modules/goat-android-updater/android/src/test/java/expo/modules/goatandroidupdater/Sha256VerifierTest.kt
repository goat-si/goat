package expo.modules.goatandroidupdater

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class Sha256VerifierTest {
  @get:Rule
  val tempFolder = TemporaryFolder()

  private val sampleDigest = "764d72d234cbd2542a9920d3a8f61cc022dfac4151f46b723bd711ca5ce8186c"
  private val sampleName = "goat2-android-beta-20261213.4-arm64-v8a.apk"

  @Test
  fun parsesStandardGnuSha256SumFormat() {
    val content = "$sampleDigest  $sampleName\n"
    assertEquals(sampleDigest, Sha256Verifier.parseSha256Sidecar(content, sampleName))
  }

  @Test
  fun parsesBinaryMarkerAndUppercaseHex() {
    val content = "${sampleDigest.uppercase()} *$sampleName\n"
    assertEquals(sampleDigest, Sha256Verifier.parseSha256Sidecar(content, sampleName))
  }

  @Test
  fun parsesBareDigestWhenNoFileNameIsPresent() {
    assertEquals(sampleDigest, Sha256Verifier.parseSha256Sidecar("$sampleDigest\n", sampleName))
  }

  @Test
  fun rejectsMismatchedFileNameOrPathSeparators() {
    assertNull(
      Sha256Verifier.parseSha256Sidecar("$sampleDigest  other-app.apk\n", sampleName),
    )
    assertNull(
      Sha256Verifier.parseSha256Sidecar("$sampleDigest  ../$sampleName\n", sampleName),
    )
    assertNull(
      Sha256Verifier.parseSha256Sidecar("$sampleDigest  dir/$sampleName\n", sampleName),
    )
    assertNull(
      Sha256Verifier.parseSha256Sidecar("$sampleDigest  dir\\$sampleName\n", sampleName),
    )
  }

  @Test
  fun rejectsMalformedShortOrMultiLineSidecars() {
    assertNull(Sha256Verifier.parseSha256Sidecar("not-a-hash  $sampleName", sampleName))
    assertNull(Sha256Verifier.parseSha256Sidecar("abcd1234  $sampleName", sampleName))
    assertNull(Sha256Verifier.parseSha256Sidecar("", sampleName))
    val multiLine = "$sampleDigest  $sampleName\n$sampleDigest  other.apk\n"
    assertNull(Sha256Verifier.parseSha256Sidecar(multiLine, sampleName))
  }

  @Test
  fun verifiesRealFileDigestAndFailsClosedOnMismatch() {
    val file = tempFolder.newFile("sample.apk")
    file.writeBytes("goat2-apk-test-payload".toByteArray(Charsets.UTF_8))
    val actual = Sha256Verifier.computeFileSha256(file)

    assertTrue(Sha256Verifier.isValidHexDigest(actual))
    assertTrue(Sha256Verifier.verifyFileSha256(file, actual))
    assertTrue(Sha256Verifier.verifyFileSha256(file, actual.uppercase()))
    assertFalse(Sha256Verifier.verifyFileSha256(file, "0".repeat(64)))
    assertFalse(Sha256Verifier.verifyFileSha256(file, "short"))
    assertFalse(Sha256Verifier.verifyFileSha256(File(tempFolder.root, "missing.apk"), actual))
  }
}
