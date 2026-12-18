package expo.modules.goathighlights

import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Pure Expo-free JNI bridge for goat-highlights syntax tokenization.
 *
 * Package name `expo.modules.goathighlights` is intentionally preserved during RN coexistence
 * so `Java_expo_modules_goathighlights_HighlightsNative_*` JNI symbols and ProGuard rules
 * remain 100% ABI-compatible across `apps/mobile` and `apps/mobile-android`.
 */
object HighlightsNative {
  init {
    System.loadLibrary("goathighlights")
  }

  /**
   * Tokenizes [source] for the given [language] identifier into a direct native-order [ByteBuffer]
   * of packed 32-bit highlight records, or returns null on error.
   *
   * Serialized because the underlying C lexer keeps the last record buffer alive until the next call.
   */
  @Synchronized
  fun tokenize(source: String, language: Int): ByteBuffer? {
    val count = nativeTokenize(source.toByteArray(Charsets.UTF_8), language)
    if (count < 0) return null
    val records = ByteBuffer.allocateDirect(count * Int.SIZE_BYTES).order(ByteOrder.nativeOrder())
    nativeCopyRecords(records)
    return records
  }

  /** Releases the cached wasm2c lexer instance and its linear memory; re-instantiated lazily. */
  @Synchronized
  fun trimMemory() {
    nativeTrimMemory()
  }

  @JvmStatic
  private external fun nativeTokenize(source: ByteArray, language: Int): Int

  @JvmStatic
  private external fun nativeCopyRecords(destination: ByteBuffer)

  @JvmStatic
  private external fun nativeTrimMemory()
}
