package si.goat.mobile.app

import android.net.LinkProperties
import android.net.NetworkCapabilities
import si.goat.mobile.core.transport.NetworkConnectivityPolicy

/** Names a network by what makes it another one. Signal strength and bandwidth estimates do not. */
internal object RoamingNetworkFingerprint {
    fun fromCapabilities(capabilities: NetworkCapabilities): String {
        val parts = ArrayList<String>(10)
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) parts += "wifi"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) parts += "cell"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) parts += "eth"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) parts += "vpn"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_BLUETOOTH)) parts += "bt"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) parts += "internet"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)) parts += "validated"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)) parts += "not_vpn"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) parts += "unmetered"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL)) {
            parts += NetworkConnectivityPolicy.CAPTIVE_PORTAL_TOKEN
        }
        return parts.joinToString("|")
    }

    fun fromLinkProperties(linkProperties: LinkProperties): String {
        val iface = linkProperties.interfaceName.orEmpty().trim()
        val addrs = linkProperties.linkAddresses
            .mapNotNull { it.address?.hostAddress }
            .sorted()
            .joinToString(",")
        val dns = linkProperties.dnsServers
            .mapNotNull { it.hostAddress }
            .sorted()
            .joinToString(",")
        val domains = linkProperties.domains.orEmpty().trim()
        return "$iface|$addrs|dns=$dns|domains=$domains"
    }
}
