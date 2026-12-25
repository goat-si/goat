package si.goat.mobile.features.settings

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UnavailableSettingsStoreTest {
    @Test
    fun readsDefaultsButRejectsWrites() {
        val store = UnavailableSettingsStore()
        val data = JSONObject(store.snapshotSectionJson("host", RustSettingsSection.NOTIFICATIONS).payloadJson).getJSONObject("data")
        assertEquals("unfocused", data.getString("turnCompleteMode"))
        assertEquals(0L, store.revision("host"))
        assertThrows(IllegalStateException::class.java) { store.mergeNotificationPreferencesJson("host", "{}") }
        assertThrows(IllegalStateException::class.java) { store.hydrateSectionJson("host", RustSettingsSection.APPEARANCE, "{}") }
    }
}
