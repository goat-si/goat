package expo.modules.goathighlights

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.lang.reflect.Modifier
import java.nio.ByteBuffer

/**
 * Verifies JNI ABI continuity for `Java_expo_modules_goathighlights_HighlightsNative_*`
 * without triggering System.loadLibrary during JVM unit tests.
 */
class HighlightsNativeContractTest {
  @Test
  fun preservesJniPackageClassAndNativeSignatures() {
    val clazz = Class.forName(
      "expo.modules.goathighlights.HighlightsNative",
      false,
      javaClass.classLoader,
    )
    assertEquals("expo.modules.goathighlights.HighlightsNative", clazz.name)

    val tokenize = clazz.getDeclaredMethod("nativeTokenize", ByteArray::class.java, Int::class.javaPrimitiveType)
    assertTrue(Modifier.isStatic(tokenize.modifiers))
    assertTrue(Modifier.isNative(tokenize.modifiers))
    assertEquals(Int::class.javaPrimitiveType, tokenize.returnType)

    val copyRecords = clazz.getDeclaredMethod("nativeCopyRecords", ByteBuffer::class.java)
    assertTrue(Modifier.isStatic(copyRecords.modifiers))
    assertTrue(Modifier.isNative(copyRecords.modifiers))
    assertEquals(Void.TYPE, copyRecords.returnType)
  }
}
