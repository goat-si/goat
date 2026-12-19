package si.goat.mobile.features.pullrequests.data

import si.goat.mobile.core.HostConnectionSummary
import si.goat.mobile.core.PreviewFixtures

/**
 * The machines the Preview PR calls answer for. [PreviewGoatCoreClient] attaches its live workspace hosts, so a
 * machine the demo disconnects is offline for pull requests too; on its own it reads the initial demo machines.
 */
class PreviewPullRequestHosts {
    @Volatile
    private var source: () -> List<HostConnectionSummary> = { PreviewFixtures.initialHosts }

    fun attach(hosts: () -> List<HostConnectionSummary>) {
        source = hosts
    }

    fun current(): List<HostConnectionSummary> = source()
}
