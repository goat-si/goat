package si.goat.mobile.core.transport

/** No transport actions are possible when the native supervisor cannot be loaded. */
internal object UnavailableSupervisorFleetBinding : SupervisorFleetBinding {
    override val isNativeRust = false
    override fun syncCatalog(hosts: List<SupervisorHostSpec>, homeHostId: String?) = emptyList<SupervisorAction>()
    override fun setHomeHost(environmentId: String?) = emptyList<SupervisorAction>()
    override fun focusHost(environmentId: String?, nowMs: Long) = emptyList<SupervisorAction>()
    override fun requestConnect(environmentId: String, nowMs: Long) = emptyList<SupervisorAction>()
    override fun onSocketConnected(environmentId: String, nowMs: Long) = emptyList<SupervisorAction>()
    override fun onSocketActivity(environmentId: String, nowMs: Long) = false
    override fun onSocketClosed(environmentId: String, closeCode: Int?, reason: String, nowMs: Long) = SupervisorHostState.Disconnected
    override fun requestDisconnect(environmentId: String) = emptyList<SupervisorAction>()
    override fun revokeHost(environmentId: String) = emptyList<SupervisorAction>()
    override fun clearHostForManualRetry(environmentId: String) = emptyList<SupervisorAction>()
    override fun setForeground(active: Boolean, nowMs: Long) = emptyList<SupervisorAction>()
    override fun onNetworkPathChanged(nowMs: Long) = emptyList<SupervisorAction>()
    override fun tick(nowMs: Long) = emptyList<SupervisorAction>()
    override fun hostState(environmentId: String) = SupervisorHostState.Disconnected
    override fun isRevoked(environmentId: String) = false
    override fun activeSocketCount() = 0
    override fun close() = Unit
}
