package si.goat.mobile.pen

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class GoatPenChannelResolverTest {
  @Test
  fun resolvesDevAndReleaseForBothRnAndNativeApplicationIds() {
    assertFalse(GoatPenChannelResolver.isDevChannel("si.goat.goat2.mobile"))
    assertTrue(GoatPenChannelResolver.isDevChannel("si.goat.goat2.mobile.dev"))
    assertFalse(GoatPenChannelResolver.isDevChannel("si.goat.goat2.native"))
    assertTrue(GoatPenChannelResolver.isDevChannel("si.goat.goat2.native.dev"))
  }

  @Test
  fun explicitChannelOverrideWinsOverPackageName() {
    assertTrue(GoatPenChannelResolver.isDevChannel("si.goat.goat2.native", explicitChannel = "dev"))
    assertFalse(GoatPenChannelResolver.isDevChannel("si.goat.goat2.native.dev", explicitChannel = "release"))
    assertTrue(GoatPenChannelResolver.isDevChannel("si.goat.goat2.native.dev", explicitChannel = "  "))
  }
}
