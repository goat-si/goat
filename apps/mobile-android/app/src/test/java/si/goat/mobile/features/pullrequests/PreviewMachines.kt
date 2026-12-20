package si.goat.mobile.features.pullrequests

import kotlinx.coroutines.runBlocking
import si.goat.mobile.preview.PreviewGoatCoreClient

/** The Preview machine these tests take offline (the workspace's cc-03 builder). */
const val OFFLINE_MACHINE = "host-cc03-ts"

/**
 * A Preview client with one online machine (the Mac Studio, where the demo pull requests live) and one offline
 * machine, taken offline the way the app does it. The Cloud Hub is removed so "All environments" reads one machine.
 */
fun previewClientWithOfflineMachine(): PreviewGoatCoreClient = PreviewGoatCoreClient().apply {
    runBlocking {
        disconnectHost(OFFLINE_MACHINE)
        removeHost("host-cloud-pen")
    }
}
