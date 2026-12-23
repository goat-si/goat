package ai.trygoat.bridge.pairing

import android.content.SharedPreferences
import android.util.Base64
import java.util.UUID

/** The one paired computer. The token is encrypted and only decrypted for a dial. */
class PairingStore(
    private val preferences: SharedPreferences,
    private val box: SecretBox,
    private val allowLoopback: Boolean,
) {
    /** A random id made on first use. It says nothing about the hardware. */
    val deviceId: String
        @Synchronized get() = preferences.getString("deviceId", null)
            ?: UUID.randomUUID().toString().also { preferences.edit().putString("deviceId", it).commit() }

    @Synchronized
    fun save(link: PairingLink) {
        val sealed = Base64.encodeToString(box.seal(link.token.toByteArray()), Base64.NO_WRAP)
        preferences.edit()
            .putString("endpoint", link.endpoint)
            .putString("token", sealed)
            .remove("refused")
            .commit()
    }

    @Synchronized
    fun load(): PairingLink? {
        val endpoint = preferences.getString("endpoint", null)
            ?.takeIf { PairingLink.isSafeEndpoint(it, allowLoopback) } ?: return null
        val sealed = preferences.getString("token", null)?.let { Base64.decode(it, Base64.NO_WRAP) } ?: return null
        val token = box.open(sealed) ?: return null
        return PairingLink(endpoint, String(token))
    }

    val isPaired: Boolean get() = preferences.contains("token")

    /** The host answered 401. The pairing is of no use any more, also after a restart of the app. */
    var isRefused: Boolean
        get() = preferences.getBoolean("refused", false)
        set(value) {
            preferences.edit().putBoolean("refused", value).commit()
        }

    @Synchronized
    fun wipe() {
        preferences.edit().remove("endpoint").remove("token").remove("refused").commit()
        box.forget()
    }
}

