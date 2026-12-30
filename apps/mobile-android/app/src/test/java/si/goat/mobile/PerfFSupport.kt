package si.goat.mobile

import androidx.activity.ComponentActivity

internal object PerfFSupport {
    internal class IsolatedComposeHost(activity: ComponentActivity) :
        si.goat.mobile.testsupport.IsolatedComposeHost(activity)
}
