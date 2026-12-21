package si.goat.mobile.core.ffi

import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.createFallbackSupervisorBinding

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 *
 * Delegates to [createFallbackSupervisorBinding] which mirrors Rust `SupervisorHandle` invariants
 * 1:1 (AWS Full Jitter `300ms..30s`, 30s healthy-uptime reset, `4430` 60s over-cap floor,
 * 5-failure 60s circuit breaker, 45s quiet keepalive + 10s pong timeout, and 1-hop
 * `MAX_ACTIVE_MOBILE_SOCKETS = 2` Home + ephemeral Direct eviction).
 */
internal object DirectSupervisorUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun create(config: SupervisorFleetConfig): SupervisorFleetBinding =
        createFallbackSupervisorBinding(config)
}
