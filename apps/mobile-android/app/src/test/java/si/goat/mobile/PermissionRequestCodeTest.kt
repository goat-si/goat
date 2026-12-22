package si.goat.mobile

import android.Manifest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.fragment.app.FragmentActivity
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * MainActivity is a FragmentActivity. Fragment 1.2.5, which biometric 1.1.0 brings in, throws "Can only use lower 16 bits
 * for requestCode" for every permission request made through the activity result API, as the camera, notification and
 * microphone requests are.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PermissionRequestCodeTest {
    @Test
    fun aFragmentActivityCanAskForAPermissionThroughTheActivityResultApi() {
        val controller = Robolectric.buildActivity(FragmentActivity::class.java).setup()
        val activity = controller.get()
        val launcher = activity.activityResultRegistry
            .register("notifications", ActivityResultContracts.RequestPermission()) {}
        launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
        assertEquals(
            listOf(Manifest.permission.POST_NOTIFICATIONS),
            shadowOf(activity).lastRequestedPermission.requestedPermissions.toList(),
        )
        controller.destroy()
    }
}
