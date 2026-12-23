package expo.modules.goatterminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.lang.reflect.Modifier

/**
 * Verifies JNI ABI continuity for `Java_expo_modules_goatterminal_GhosttyBridge_*`
 * without triggering System.loadLibrary during JVM unit tests.
 */
class GhosttyBridgeContractTest {
  @Test
  fun preservesJniPackageClassAndNativeMethods() {
    val clazz = Class.forName(
      "expo.modules.goatterminal.GhosttyBridge",
      false,
      javaClass.classLoader,
    )
    assertEquals("expo.modules.goatterminal.GhosttyBridge", clazz.name)

    val expectedNativeNames = setOf(
      "nativeCreate",
      "nativeDestroy",
      "nativeFeed",
      "nativeResize",
      "nativeScroll",
      "nativeSetTheme",
      "nativeSnapshot",
      "nativeSelectWordAt",
      "nativeExtendSelection",
      "nativeSelectAll",
      "nativeClearSelection",
      "nativeGetSelectionText",
      "nativeModes",
      "nativeTapTarget",
    )
    val actualNative = clazz.declaredMethods
      .filter { Modifier.isNative(it.modifiers) && Modifier.isStatic(it.modifiers) }
      .map { it.name }
      .toSet()
    assertEquals(expectedNativeNames, actualNative)
    val adapter = Class.forName("expo.modules.goatterminal.GhosttyTerminalNativeBridge", false, javaClass.classLoader)
    assertTrue(adapter.interfaces.any { it.name == "si.goat.mobile.terminal.TerminalNativeBridge" })
  }
}
