package expo.modules.goatpenrs

/**
 * One goat.mobile.pen_services.v1 service group (apps/mobile/src/lib/penServicesSwitch.ts) on the GoatPenRs module.
 *
 * Each group owns one file, GoatPenRs<Group>.kt: its descriptor and its Expo class GoatPenRs.<jsName>, whose static
 * functions are the group's whole JS surface. version() tells JS whether this binary has the group's Rust path: JS keeps
 * the group on its fallback (Go, or off for the outbox) unless it is at least PEN_SERVICE_RUST_VERSION, so a JS update
 * running on an older binary never reaches a missing function.
 */
internal class GoatPenRsServiceGroup(
  /** The group id in penServicesSwitch.ts. */
  val id: String,
  /** The class JS reads: GoatPenRs.<jsName>. */
  val jsName: String,
  /** 0 while this binary has no Rust path for the group. */
  val rustVersion: Int,
  /** Events the group sends through the module; declared once with the module's own (see [GoatPenRsServiceGroups.events]). */
  val events: List<String> = emptyList(),
)

internal object GoatPenRsServiceGroups {
  /** Registration order. Each group's class is added by its own line in GoatPenRsModule.definition(). */
  val all: List<GoatPenRsServiceGroup> = listOf(
    PAIRING_SERVICE_GROUP,
    HTTP_MEDIA_SERVICE_GROUP,
    SLEEP_SERVICE_GROUP,
    OUTBOX_SERVICE_GROUP,
  )

  /**
   * The module's single event list: its own events, then each group's. On Android, Expo keeps only the last events
   * declaration, so a group must never declare its own. A name declared twice stops the module.
   */
  fun events(core: List<String>, groups: List<GoatPenRsServiceGroup> = all): Array<String> {
    val names = core + groups.flatMap { it.events }
    val repeated = names.groupingBy { it }.eachCount().filterValues { it > 1 }.keys
    check(repeated.isEmpty()) { "GoatPenRs events declared twice: $repeated" }
    return names.toTypedArray()
  }
}
