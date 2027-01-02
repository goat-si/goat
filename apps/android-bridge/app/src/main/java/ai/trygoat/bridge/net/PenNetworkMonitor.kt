package ai.trygoat.bridge.net

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * The network interfaces of the phone as Android reports them. Since Android 11 an app cannot list interfaces through netlink,
 * so a Pen 2 stream adapter takes its addresses from here too.
 */
class PenNetworkMonitor(private val connectivity: ConnectivityManager) {
    private val table = NetworkTable()
    private val mutable = MutableStateFlow(NetworkState())
    val state: StateFlow<NetworkState> = mutable
    private var started = false

    private inner class Callback(private val isDefault: Boolean) : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (isDefault) mutable.value = table.setDefault(network.networkHandle)
        }

        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
            mutable.value = table.update(network.networkHandle) { before ->
                before.copy(
                    interfaceName = properties.interfaceName,
                    addresses = properties.linkAddresses.mapNotNull { it.address?.hostAddress },
                    dnsServers = properties.dnsServers.mapNotNull { it.hostAddress },
                )
            }
        }

        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            mutable.value = table.update(network.networkHandle) { before ->
                before.copy(
                    transport = transportName(capabilities),
                    hasInternet = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET),
                    isValidated = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED),
                )
            }
        }

        override fun onBlockedStatusChanged(network: Network, blocked: Boolean) {
            mutable.value = table.update(network.networkHandle) { it.copy(isBlocked = blocked) }
        }

        override fun onLost(network: Network) {
            // The default moves to another network without being lost, so only the matching callback may clear it.
            mutable.value = table.lost(network.networkHandle)
        }
    }

    private val all = Callback(isDefault = false)
    private val default = Callback(isDefault = true)

    @Synchronized
    fun start() {
        if (started) return
        started = true
        val request = NetworkRequest.Builder()
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .build()
        connectivity.registerNetworkCallback(request, all)
        connectivity.registerDefaultNetworkCallback(default)
    }

    @Synchronized
    fun stop() {
        if (!started) return
        started = false
        connectivity.unregisterNetworkCallback(all)
        connectivity.unregisterNetworkCallback(default)
        // What was true now can be wrong at the next start.
        mutable.value = table.clear()
    }

    private fun transportName(capabilities: NetworkCapabilities): String = when {
        capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
        capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
        capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "cellular"
        capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet"
        else -> "other"
    }
}

