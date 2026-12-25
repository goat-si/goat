package si.goat.mobile.features.settings

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UnavailablePreferencesStoreTest {
    @Test
    fun appliesPatchesToVolatileDefaults() {
        val store = UnavailablePreferencesStore(null)
        assertEquals(RustClientPreferences(), store.snapshot())
        assertFalse(store.applyPatchJson("{\"syncHostTheme\":false}").syncHostTheme)
        assertEquals(1L, store.revision())
        assertFalse(store.snapshot().syncHostTheme)
        assertEquals(RustClientPreferences(), store.resetDefaults())
    }
}
