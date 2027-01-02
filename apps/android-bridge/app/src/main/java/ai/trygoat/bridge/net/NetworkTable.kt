package ai.trygoat.bridge.net

data class NetworkSnapshot(
    val handle: Long,
    val interfaceName: String? = null,
    val addresses: List<String> = emptyList(),
    val dnsServers: List<String> = emptyList(),
    val transport: String = "other",
    val hasInternet: Boolean = false,
    val isValidated: Boolean = false,
    val isBlocked: Boolean = false,
) {
    /**
     * Composite route identity (`handle|validated|iface|addresses|dns`) used to detect validation
     * promotions and IP/DNS changes on the same network handle.
     */
    val routeKey: String
        get() = listOf(
            handle.toString(),
            if (isValidated) "1" else "0",
            interfaceName.orEmpty(),
            addresses.sorted().joinToString(","),
            dnsServers.sorted().joinToString(","),
        ).joinToString("|")
}

data class NetworkState(val networks: List<NetworkSnapshot> = emptyList(), val defaultHandle: Long? = null) {
    val current: NetworkSnapshot? get() = networks.firstOrNull { it.handle == defaultHandle }

    /** Composite route key of the active default network, or null when offline/unassigned. */
    val currentRouteKey: String? get() = current?.routeKey

    /** The phone can reach a computer through its default network, and Android does not hold this app back. */
    val isOnline: Boolean get() = current?.let { it.hasInternet && !it.isBlocked } == true
}

/** Collects what Android reports about each network. Reports for one network can arrive in any order. */
class NetworkTable {
    private val networks = LinkedHashMap<Long, NetworkSnapshot>()
    private var defaultHandle: Long? = null

    @Synchronized
    fun update(handle: Long, change: (NetworkSnapshot) -> NetworkSnapshot): NetworkState {
        networks[handle] = change(networks[handle] ?: NetworkSnapshot(handle))
        return state()
    }

    @Synchronized
    fun setDefault(handle: Long): NetworkState {
        defaultHandle = handle
        networks.getOrPut(handle) { NetworkSnapshot(handle) }
        return state()
    }

    @Synchronized
    fun lost(handle: Long): NetworkState {
        networks.remove(handle)
        if (defaultHandle == handle) defaultHandle = null
        return state()
    }

    @Synchronized
    fun clear(): NetworkState {
        networks.clear()
        defaultHandle = null
        return state()
    }

    @Synchronized
    fun state(): NetworkState = NetworkState(networks.values.toList(), defaultHandle)
}

