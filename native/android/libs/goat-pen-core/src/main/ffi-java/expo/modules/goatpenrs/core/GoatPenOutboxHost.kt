package expo.modules.goatpenrs.core

/**
 * Lazily constructed [PenOutboxRegistry] cell so outbox creation happens only on first use.
 */
class GoatPenOutboxCell {
  private var registry: PenOutboxRegistry? = null

  @Synchronized fun get(): PenOutboxRegistry = registry ?: PenOutboxRegistry().also { registry = it }

  @Synchronized fun existing(): PenOutboxRegistry? = registry
}
