package si.goat.mobile.core.push

import android.content.Context

/** Device-local switch shared by Settings and both local alert feeds. */
internal class PhoneAlertPreferences(context: Context) {
    private val preferences = context.applicationContext.getSharedPreferences("phone_alerts", Context.MODE_PRIVATE)
    var prompted: Boolean
        get() = preferences.getBoolean("prompted", false)
        set(value) { preferences.edit().putBoolean("prompted", value).apply() }
    var enabled: Boolean
        get() = preferences.getBoolean("local_alerts_on", true)
        set(value) { preferences.edit().putBoolean("local_alerts_on", value).apply() }
}
