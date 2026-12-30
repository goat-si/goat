package si.goat.mobile.app

import android.net.LinkProperties
import android.net.NetworkCapabilities

/**
 * Extracts topology-only fingerprints from Android [NetworkCapabilities] and [LinkProperties]
 * so roaming recovery reacts to Wi-Fi/Cellular/Ethernet/VPN/Tailscale/IP/DNS transitions while
 * ignoring noisy signal-strength (RSSI) or bandwidth estimate ticks.
 */
internal object RoamingNetworkFingerprint {
    fun fromCapabilities(capabilities: NetworkCapabilities): String {
        val parts = ArrayList<String>(9)
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) parts += "wifi"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) parts += "cell"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) parts += "eth"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) parts += "vpn"
        if (capabilities.hasTransport(NetworkCapabilities.TRANSPORT_BLUETOOTH)) parts += "bt"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) parts += "internet"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)) parts += "validated"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)) parts += "not_vpn"
        if (capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) parts += "unmetered"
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
