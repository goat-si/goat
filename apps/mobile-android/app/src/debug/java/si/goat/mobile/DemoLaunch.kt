package si.goat.mobile

import android.content.Intent
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PenChannel
import si.goat.mobile.core.PreviewGoatCoreClient

/**
 * Debug builds only: boot the app on preview fixture data without a paired host, for screenshots
 * and contact sheets.
 *
 *     adb shell am start -S -n si.goat.goat2.native/si.goat.mobile.MainActivity --ez si.goat.mobile.DEMO true
 *
 * The release source set has a twin of this object that ignores the extra, so release builds
 * carry neither the switch nor the fixtures (see verifyPreviewReleaseExcludesDemoLaunch).
 */
internal object DemoLaunch {
    const val EXTRA_DEMO: String = "si.goat.mobile.DEMO"

    fun clientFor(intent: Intent?, penChannel: PenChannel): GoatCoreClient? =
        if (intent?.getBooleanExtra(EXTRA_DEMO, false) == true) {
            PreviewGoatCoreClient(penChannel = penChannel, pullRequestEnvironmentIds = mapOf("env-office" to "host-mac-lan"))
        } else {
            null
        }
}
