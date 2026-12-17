package expo.modules.goatnativecontrols

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest

/**
 * Reports the phone's networks for the direct-versus-relay re-race (Part 8 TS-4). The request drops NOT_VPN, so VPN
 * networks (Tailscale) are reported beside Wi-Fi and cellular; expo-network's connection type does not change when a
 * VPN comes up. The summary names each network's transports, whether it is validated and its interface name: never an
 * address. The iOS twin is ios/PenNetworkPath.swift. Needs ACCESS_NETWORK_STATE (expo-network declares it).
 */
internal class PenNetworkPath(context: Context) {
  private val connectivity = context.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
  private val lock = Any()
  /** Each network's summary and whether Android validated it (reaches the internet). */
  private val networks = mutableMapOf<Network, Pair<String, Boolean>>()
  private var callback: ConnectivityManager.NetworkCallback? = null
  private var last: String? = null
  private var onChange: ((String, Boolean) -> Unit)? = null

  fun start(onChange: (summary: String, satisfied: Boolean) -> Unit) {
    val cm = connectivity ?: return
    synchronized(lock) {
      if (callback != null) return
      this.onChange = onChange
    }
    val cb = object : ConnectivityManager.NetworkCallback() {
      override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
        update(network, describe(caps, cm.getLinkProperties(network)) to isValidated(caps))
      }
      override fun onLinkPropertiesChanged(network: Network, link: LinkProperties) {
        val caps = cm.getNetworkCapabilities(network) ?: return
        update(network, describe(caps, link) to isValidated(caps))
      }
      override fun onLost(network: Network) {
        update(network, null)
      }
    }
    val request = NetworkRequest.Builder()
      .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
      .build()
    val registered = runCatching { cm.registerNetworkCallback(request, cb) }.isSuccess
    if (registered) synchronized(lock) { callback = cb } else synchronized(lock) { this.onChange = null }
  }

  fun stop() {
    val cb = synchronized(lock) {
      val cb = callback
      callback = null
      onChange = null
      networks.clear()
      last = null
      cb
    }
    if (cb != null) runCatching { connectivity?.unregisterNetworkCallback(cb) }
  }

  fun current(): String? = synchronized(lock) { last }

  private fun update(network: Network, summary: Pair<String, Boolean>?) {
    val (changed, current, satisfied, listener) = synchronized(lock) {
      if (callback == null && onChange == null) return
      if (summary == null) networks.remove(network) else networks[network] = summary
      val next = summaryOf(networks.values.map { it.first })
      val changed = next != last
      last = next
      Quad(changed, next, networks.values.any { it.second }, onChange)
    }
    if (changed) listener?.invoke(current, satisfied)
  }

  private data class Quad(val changed: Boolean, val summary: String, val satisfied: Boolean, val listener: ((String, Boolean) -> Unit)?)

  companion object {
    private val TRANSPORTS = listOf(
      NetworkCapabilities.TRANSPORT_WIFI to "wifi",
      NetworkCapabilities.TRANSPORT_CELLULAR to "cellular",
      NetworkCapabilities.TRANSPORT_ETHERNET to "wired",
      NetworkCapabilities.TRANSPORT_VPN to "vpn",
    )

    fun isValidated(caps: NetworkCapabilities): Boolean = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)

    fun describe(caps: NetworkCapabilities, link: LinkProperties?): String {
      val kinds = TRANSPORTS.filter { caps.hasTransport(it.first) }.joinToString("+") { it.second }.ifEmpty { "other" }
      val validated = if (isValidated(caps)) "validated" else "unvalidated"
      return "$kinds:$validated:${link?.interfaceName ?: ""}"
    }

    /** One line for the set of networks, independent of callback order. */
    fun summaryOf(networks: Collection<String>): String {
      val status = if (networks.isEmpty()) "unsatisfied" else "satisfied"
      return "$status|" + networks.sorted().joinToString(",")
    }
  }
}
