package si.goat.mobile.features.secrets

import android.app.Activity
import android.view.WindowManager
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SecretWindowSecureGuardTest {
    @Test fun holdersAndForeignFlag() {
        val a = Robolectric.buildActivity(Activity::class.java).setup().get().window
        val b = Robolectric.buildActivity(Activity::class.java).setup().get().window
        b.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        val guard = SecretWindowSecureGuard()
        val one = guard.acquire(a); val two = guard.acquire(a); val other = guard.acquire(b)
        assertEquals(2, guard.holders(a))
        one.close(); one.close()
        assertEquals(1, guard.holders(a))
        assertTrue(a.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
        two.close(); other.close()
        assertEquals(0, guard.holders(a))
        assertEquals(0, a.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE)
        assertTrue(b.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
    }
}
