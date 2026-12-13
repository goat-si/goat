package expo.modules.goatandroidupdater

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AbiSelectorTest {
  private val allBetaAbis = setOf("arm64-v8a", "armeabi-v7a", "x86", "x86_64")

  @Test
  fun selectsArm64BeforeArmv7On64BitDevice() {
    val selected = AbiSelector.selectBestAbi(
      listOf("arm64-v8a", "armeabi-v7a", "armeabi"),
      allBetaAbis,
    )
    assertEquals("arm64-v8a", selected)
  }

  @Test
  fun fallsBackToNextSupportedAbiWhenPrimaryIsUnavailable() {
    val selected = AbiSelector.selectBestAbi(
      listOf("arm64-v8a", "armeabi-v7a"),
      setOf("armeabi-v7a", "x86"),
    )
    assertEquals("armeabi-v7a", selected)
  }

  @Test
  fun distinguishesX8664FromX86InPreferenceOrder() {
    assertEquals(
      "x86_64",
      AbiSelector.selectBestAbi(listOf("x86_64", "x86"), allBetaAbis),
    )
    assertEquals(
      "x86",
      AbiSelector.selectBestAbi(listOf("x86"), allBetaAbis),
    )
  }

  @Test
  fun returnsNullWhenNoSupportedAbiMatches() {
    assertNull(AbiSelector.selectBestAbi(listOf("riscv64", "mips"), allBetaAbis))
    assertNull(AbiSelector.selectBestAbi(emptyList(), allBetaAbis))
  }
}
