package si.goat.mobile.crash

import android.app.Application
import android.app.LocaleManager
import android.app.NotificationManager
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.graphics.Rect
import android.net.Uri
import android.os.BadParcelableException
import android.os.Bundle
import android.os.LocaleList
import android.os.Parcelable
import android.service.notification.StatusBarNotification
import android.view.Gravity
import android.view.View
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalView
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.Dispatchers
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowAudioRecord
import org.robolectric.shadows.ShadowNotificationManager
import si.goat.mobile.Beta33TouchScreen
import si.goat.mobile.Beta9ThreadsNotesBotsFixtures
import si.goat.mobile.core.ffi.DirectThreadListUniFfi
import si.goat.mobile.core.ffi.RustFillGroupId
import si.goat.mobile.core.ffi.RustFillPlanner
import si.goat.mobile.core.ffi.RustFillRead
import si.goat.mobile.core.ffi.RustFillStatus
import si.goat.mobile.core.ffi.ThreadListFfi
import si.goat.mobile.core.i18n.AndroidSettingsAppLocaleStore
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.PhoneAlertGroups
import si.goat.mobile.core.push.SealedPushProvisioner
import si.goat.mobile.core.push.SealedPushStore
import si.goat.mobile.core.rpc.LiveThreadFill
import si.goat.mobile.core.storage.AndroidEncryptedSecretStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.media.studio.PickedImageReadResult
import si.goat.mobile.features.media.studio.readPickedImageFromUri
import si.goat.mobile.features.secrets.PendingComposerSecretsStore
import si.goat.mobile.features.secrets.SecretHostTrust
import si.goat.mobile.features.settings.SettingsLocale
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.features.voice.AndroidPcmVoiceCaptureBackend
import si.goat.mobile.features.voice.CoveringWindows
import si.goat.mobile.features.voice.VoicePillPlacement
import si.goat.mobile.features.voice.VoicePillWindow
import si.goat.mobile.features.voice.live.LiveVoiceByokProvider
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.testsupport.InMemorySecretStore

@Implements(value = LocaleManager::class, minSdk = 33)
class LanguageServiceAway {
    @Implementation
    fun getApplicationLocales(): LocaleList = throw RuntimeException("DeadObjectException")

    @Implementation
    fun setApplicationLocales(locales: LocaleList): Unit = throw RuntimeException("DeadObjectException")
}

@Implements(NotificationManager::class)
class NotificationListAway : ShadowNotificationManager() {
    @Implementation
    public override fun getActiveNotifications(): Array<StatusBarNotification> = throw RuntimeException("DeadObjectException")
}

class PhotosThatRefuse : ContentProvider() {
    override fun onCreate() = true
    override fun getType(uri: Uri): String = throw SecurityException("no permission")
    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?) = null
    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?) = 0
}

/** Android and other apps answer with an exception when they are away or say no. The app goes on. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AndroidRefusesTest {
    private val context: Context = RuntimeEnvironment.getApplication()

    @After
    fun tearDown() = ShadowAudioRecord.clearSource()

    // ---- The encrypted store ----

    /** As after a restore from another phone, whose keystore made the file. */
    private val refusing = AndroidEncryptedSecretStore.fromSharedPreferencesForTests(
        java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(SharedPreferences::class.java)) { _, _, _ ->
            throw SecurityException("Could not decrypt value.")
        } as SharedPreferences,
    )

    @Test
    fun aStoreThatRefusesSaysThatNothingWasWritten() {
        assertFalse(refusing.putString("k", "v"))
        assertFalse(refusing.remove("k"))
        // Null would mean that nothing is stored, and the phone would make a new key over the one it has.
        assertThrows(SecurityException::class.java) { refusing.getString("k") }
        assertThrows(SecurityException::class.java) { refusing.contains("k") }
    }

    @Test
    fun pushKeysWithAStoreThatRefuses() {
        val provisioner = SealedPushProvisioner(SealedPushStore(refusing))
        assertNull(provisioner.begin("socket", "env", "account", "device"))
        assertFalse("The keys are still there", provisioner.forget("env"))
        assertTrue(SealedPushProvisioner(SealedPushStore(InMemorySecretStore())).forget("env"))
    }

    @Test
    fun aHostWhoseSealingCannotBeReadCountsAsOneThatOfferedIt() {
        val trust = SecretHostTrust(refusing)
        trust.rememberSealing("host")
        assertTrue(trust.hasOfferedSealing("host"))
        val readable = SecretHostTrust(InMemorySecretStore())
        assertFalse(readable.hasOfferedSealing("host"))
        readable.rememberSealing("host")
        assertTrue(readable.hasOfferedSealing("host"))
    }

    @Test
    fun aVoiceKeyThatCouldNotBeRemovedStaysOnThePage() {
        val keys = InMemorySecretStore()
        var isRefusing = false
        val store = LiveVoiceV2ByokStore(object : SecureSecretStore by keys {
            override fun remove(key: String) = if (isRefusing) false else keys.remove(key)
        })
        assertTrue(store.saveLocalKey(LiveVoiceByokProvider.ELEVENLABS, "el_prod_topsecret_key_4321").isSuccess)
        isRefusing = true
        assertFalse(store.removeLocalKey(LiveVoiceByokProvider.ELEVENLABS))
        store.clearAllLocalKeys()
        assertTrue(LiveVoiceByokProvider.ELEVENLABS in store.state.value.configuredLocalProviders)
        isRefusing = false
        assertTrue(store.removeLocalKey(LiveVoiceByokProvider.ELEVENLABS))
        assertTrue(store.state.value.configuredLocalProviders.isEmpty())
    }

    // ---- System services ----

    @Test
    @Config(shadows = [LanguageServiceAway::class])
    fun theLanguageService() {
        val store = AndroidSettingsAppLocaleStore(context)
        assertEquals(SettingsLocale.SYSTEM, store.locale.value)
        assertNotNull(store.setLocale(SettingsLocale.KO))
        assertEquals(SettingsLocale.SYSTEM, store.locale.value)
    }

    @Test
    @Config(shadows = [NotificationListAway::class])
    fun theListOfNotifications() {
        PhoneAlertGroups.cancelIf(context) { true }
        PhoneAlertGroups.cancelAnswered(context, "tag", 1, "event")
    }

    /** The voice pill needs a window of the activity, which is gone while it closes. */
    @Test
    fun aVoicePillWithoutAnActivity() {
        val screen = Beta33TouchScreen {
            CompositionLocalProvider(LocalView provides View(context)) {
                VoicePillWindow(CoveringWindows(View(context)), VoicePillPlacement(Gravity.TOP), "Voice") { BasicText("pill") }
            }
            BasicText("still here")
        }
        try {
            assertTrue(screen.has("still here"))
        } finally {
            screen.close()
        }
    }

    @Test
    fun theSecretsOfAMessageFirstUsedOnAnotherThread() {
        var error: Throwable? = null
        Thread { error = runCatching { PendingComposerSecretsStore.shared }.exceptionOrNull() }.apply { start(); join() }
        assertNull(error)
    }

    @Test
    fun aMicrophoneThatFailsWhileItRecords() {
        ShadowAudioRecord.setSourceProvider {
            object : ShadowAudioRecord.AudioRecordSource {
                override fun readInByteArray(audioData: ByteArray, offsetInBytes: Int, sizeInBytes: Int, isBlocking: Boolean): Int =
                    throw OutOfMemoryError("the recording does not fit")
            }
        }
        val uncaught = java.util.concurrent.CopyOnWriteArrayList<Throwable>()
        val before = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { _, error -> uncaught += error }
        try {
            val microphone = AndroidPcmVoiceCaptureBackend(context)
            runBlocking {
                microphone.startRecording(5, 16_000)
                assertNull("Nothing was heard", microphone.stopRecording())
            }
        } finally {
            Thread.setDefaultUncaughtExceptionHandler(before)
        }
        assertEquals(emptyList<Throwable>(), uncaught.toList())
    }

    // ---- Other apps ----

    @Test
    fun aShareWithFilesOfAnotherType() {
        val intent = Intent(Intent.ACTION_SEND_MULTIPLE).setType("image/*").putExtra(Intent.EXTRA_TEXT, "words")
            .putParcelableArrayListExtra(Intent.EXTRA_STREAM, arrayListOf<Parcelable>(Bundle()))
        assertEquals("words", ShareIntentIntake.validateIntent(context, intent)?.text)
    }

    @Test
    fun aShareOfAClassThisAppDoesNotHave() {
        class Unreadable : Intent(ACTION_SEND) {
            override fun getCharSequenceExtra(name: String?): CharSequence = throw BadParcelableException("ClassNotFoundException")
            override fun <T : Any?> getParcelableExtra(name: String?, clazz: Class<T>): T = throw BadParcelableException("ClassNotFoundException")
        }
        assertNull(ShareIntentIntake.validateIntent(context, Unreadable().setType("text/plain")))
    }

    /** Android 13 and later read such a value only when it is asked for, after the list of the names. */
    @Test
    fun anExtraOfAClassThisAppDoesNotHave() {
        val parcel = android.os.Parcel.obtain()
        parcel.writeBundle(Bundle().apply { putParcelable("custom", Rect(1, 2, 3, 4)); putString("url", "x") })
        parcel.setDataPosition(0)
        val extras = checkNotNull(parcel.readBundle(object : ClassLoader(null) {
            override fun loadClass(name: String, resolve: Boolean): Class<*> = throw ClassNotFoundException(name)
        }))
        assertTrue("custom" in extras.keySet())
        assertThrows(BadParcelableException::class.java) { @Suppress("DEPRECATION") extras.get("custom") }
        assertNull(GoatPushMessageHandler.extractDeepLinkFromPushExtras(extras))
    }

    @Test
    fun aPhotoOfAnAppThatSaysNo() {
        Robolectric.setupContentProvider(PhotosThatRefuse::class.java, "photos.refuse")
        val read = runBlocking { readPickedImageFromUri(context, Uri.parse("content://photos.refuse/1.png")) }
        assertTrue("$read", read is PickedImageReadResult.Unreadable)
    }

    // ---- The shared core ----

    @Test
    fun aPageRequestThatIsNoJson() {
        val failed = mutableListOf<Long>()
        val reads = ArrayDeque(listOf(RustFillRead(7L, RustFillGroupId("env", null, "other"), "not json")))
        val planner = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(RustFillPlanner::class.java)) { _, method, args ->
            when (method.name) {
                "nextReads" -> listOfNotNull(reads.removeFirstOrNull())
                "failRead" -> { failed += args[0] as Long; null }
                "status" -> RustFillStatus()
                "groupStates" -> emptyMap<RustFillGroupId, Any>()
                else -> null
            }
        } as RustFillPlanner
        val uncaught = mutableListOf<Throwable>()
        val thread = Thread.currentThread()
        val before = thread.uncaughtExceptionHandler
        thread.setUncaughtExceptionHandler { _, error -> uncaught += error }
        try {
            val runtime = object : Beta9ThreadsNotesBotsFixtures() {}.makeRuntime(dispatcher = Dispatchers.Unconfined)
            LiveThreadFill(runtime, object : ThreadListFfi by DirectThreadListUniFfi { override fun fillPlanner() = planner }).retry()
        } finally {
            thread.uncaughtExceptionHandler = before
        }
        assertEquals(emptyList<Throwable>(), uncaught)
        assertEquals("The group shows that it could not be read", listOf(7L), failed)
    }
}
