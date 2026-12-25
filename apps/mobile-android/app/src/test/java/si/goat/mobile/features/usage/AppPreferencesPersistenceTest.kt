package si.goat.mobile.features.usage

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.storage.SharedPreferencesAppPreferencesStore
import si.goat.mobile.core.rpc.UnboundGoatCoreClient

/**
 * Pass-5 N6-105 (A13 half) verification: AppPreferences (themeMode, separate lightThemeId and
 * darkThemeId, dynamicColorEnabled, notificationPrivacy) persist across UnboundGoatCoreClient
 * instances via SharedPreferencesAppPreferencesStore.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AppPreferencesPersistenceTest {

    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        SharedPreferencesAppPreferencesStore(context).clear()
    }

    @After
    fun tearDown() {
        SharedPreferencesAppPreferencesStore(context).clear()
    }

    @Test
    fun unboundCoreClientPersistsPerAppearanceThemesModeAndPrivacyAcrossRestart() = runTest {
        val store = SharedPreferencesAppPreferencesStore(context)
        val firstClient = UnboundGoatCoreClient(preferencesStore = store)

        assertEquals(AppPreferences(), firstClient.preferences.value)
        assertEquals(CoreActionResult.Accepted, firstClient.updateAppTheme(AppThemeMode.DARK))
        assertEquals(CoreActionResult.Accepted, firstClient.setThemeIdForAppearance(darkTheme = false, themeId = "grove"))
        assertEquals(
            CoreActionResult.Accepted,
            firstClient.setThemeIdForAppearance(darkTheme = true, themeId = AppPreferences.MATERIAL_YOU_THEME_ID),
        )
        assertEquals(
            CoreActionResult.Accepted,
            firstClient.setNotificationPrivacy(NotificationPrivacyMode.SAFE_GENERIC),
        )

        // Simulate process restart with a fresh client backed by the same SharedPreferences store.
        val restartedClient = UnboundGoatCoreClient(preferencesStore = SharedPreferencesAppPreferencesStore(context))
        val restored = restartedClient.preferences.value
        assertEquals(AppThemeMode.DARK, restored.themeMode)
        assertEquals("grove", restored.lightThemeId)
        assertEquals(AppPreferences.MATERIAL_YOU_THEME_ID, restored.darkThemeId)
        assertFalse(restored.isMaterialYouActive(darkTheme = false, sdkInt = 34))
        assertTrue(restored.isMaterialYouActive(darkTheme = true, sdkInt = 34))
        assertEquals("a choice made since stays", NotificationPrivacyMode.SAFE_GENERIC, restored.notificationPrivacy)
    }

    @Test
    fun aPhoneThatHadTheAppIsMovedToPreviewsOnceAndTold() {
        val prefs = context.getSharedPreferences(OWN_FILE, Context.MODE_PRIVATE)
        prefs.edit().putString("theme_mode", "DARK").putString("notification_privacy", "safe_generic").commit()
        // A push starts the app: nothing changes, however often.
        repeat(2) {
            val background = SharedPreferencesAppPreferencesStore(context, OWN_FILE)
            assertEquals(NotificationPrivacyMode.SAFE_GENERIC, background.load().notificationPrivacy)
            assertTrue(background.hidesByOldDefault.value)
            assertFalse(background.previewNotice.value)
        }
        // The person opens it (PreviewNoticeHost).
        val opened = SharedPreferencesAppPreferencesStore(context, OWN_FILE)
        opened.save(opened.load().copy(notificationPrivacy = NotificationPrivacyMode.FULL))
        assertTrue(opened.previewNotice.value)
        assertFalse(opened.hidesByOldDefault.value)

        // Unanswered, the notice is still there after a restart. "Hide content" is then a choice and stays.
        val restarted = SharedPreferencesAppPreferencesStore(context, OWN_FILE)
        assertEquals(NotificationPrivacyMode.FULL, restarted.load().notificationPrivacy)
        assertTrue(restarted.previewNotice.value)
        restarted.save(restarted.load().copy(notificationPrivacy = NotificationPrivacyMode.SAFE_GENERIC))
        restarted.previewNoticeAnswered()
        val later = SharedPreferencesAppPreferencesStore(context, OWN_FILE)
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, later.load().notificationPrivacy)
        assertFalse(later.previewNotice.value)
    }

    @Test
    fun aNewInstallAndAnEarlierFullChoiceGetNoNotice() {
        val fresh = SharedPreferencesAppPreferencesStore(context, OWN_FILE)
        assertEquals(NotificationPrivacyMode.FULL, fresh.load().notificationPrivacy)
        assertFalse(fresh.previewNotice.value)
        fresh.clear()
        context.getSharedPreferences(OWN_FILE, Context.MODE_PRIVATE).edit().putString("notification_privacy", "full").commit()
        val chosen = SharedPreferencesAppPreferencesStore(context, OWN_FILE)
        assertEquals(NotificationPrivacyMode.FULL, chosen.load().notificationPrivacy)
        assertFalse(chosen.previewNotice.value)
        assertFalse(chosen.hidesByOldDefault.value)
    }

    @Test
    fun legacySingleThemeKeyFallsBackIntoBothAppearancesAndIgnoresCorruptValues() {
        val prefs = context.getSharedPreferences(SharedPreferencesAppPreferencesStore.PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit()
            .putString("theme_mode", "UNKNOWN_MODE")
            .putString("theme_id", "ocean")
            .putString("notification_privacy", "INVALID")
            .apply()

        val loaded = SharedPreferencesAppPreferencesStore(context).load()
        assertEquals(AppThemeMode.SYSTEM, loaded.themeMode)
        assertEquals("ocean", loaded.lightThemeId)
        assertEquals("ocean", loaded.darkThemeId)
        assertEquals(NotificationPrivacyMode.SAFE_GENERIC, loaded.notificationPrivacy)
    }

    @Suppress("DEPRECATION")
    @Test
    @Config(sdk = [34], qualifiers = "night")
    fun legacySetThemeIdInSystemDarkModeRoutesToDarkAppearanceAndPersists() = runTest {
        val store = SharedPreferencesAppPreferencesStore(context)
        assertTrue(store.isSystemDarkTheme())
        val client = UnboundGoatCoreClient(preferencesStore = store)
        assertEquals(CoreActionResult.Accepted, client.setThemeIdForAppearance(darkTheme = false, themeId = "grove"))
        assertEquals(CoreActionResult.Accepted, client.setThemeIdForAppearance(darkTheme = true, themeId = "ember"))

        assertEquals(CoreActionResult.Accepted, client.setThemeId("ocean"))
        assertEquals("grove", client.preferences.value.lightThemeId)
        assertEquals("ocean", client.preferences.value.darkThemeId)

        val restored = UnboundGoatCoreClient(preferencesStore = SharedPreferencesAppPreferencesStore(context)).preferences.value
        assertEquals("grove", restored.lightThemeId)
        assertEquals("ocean", restored.darkThemeId)
    }

    private companion object {
        /** The app reads its own file in the background while a test runs, and marks an empty one as a new install. */
        const val OWN_FILE = "preview_move_test"
    }
}
