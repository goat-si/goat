package si.goat.mobile

import android.content.Intent
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.PenChannel

/** Release builds have no demo launch: the app always starts on the real core client. */
internal object DemoLaunch {
    @Suppress("UNUSED_PARAMETER")
    fun clientFor(intent: Intent?, penChannel: PenChannel): GoatCoreClient? = null
}
