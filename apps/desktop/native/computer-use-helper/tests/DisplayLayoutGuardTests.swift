// Pure checks of DisplayLayoutGuard.swift (Stage Manager + <1280pt logical display width guard).

import CoreGraphics
import Foundation

private var failed = false
private func check(_ name: String, _ condition: Bool) {
  if condition {
    print("ok   \(name)")
  } else {
    fputs("FAIL \(name)\n", stderr)
    failed = true
  }
}

@main
struct DisplayLayoutGuardTests {
  static func main() {
    let mainWide = DisplayBoundsInfo(
      displayID: 1, bounds: CGRect(x: 0, y: 0, width: 1728, height: 1117), isMain: true)
    let narrowSecondary = DisplayBoundsInfo(
      displayID: 2, bounds: CGRect(x: 1728, y: 0, width: 1024, height: 768), isMain: false)
    let exact1280 = DisplayBoundsInfo(
      displayID: 3, bounds: CGRect(x: 0, y: 0, width: 1280, height: 800), isMain: true)

    let okReport = DisplayLayoutGuard.evaluate(
      stageManagerEnabled: false, displays: [mainWide, narrowSecondary],
      windowFrame: CGRect(x: 100, y: 100, width: 900, height: 600))
    check(
      "window on >=1280pt display with Stage Manager off is ok even if secondary display is narrow",
      okReport.status == "ok" && !okReport.belowMinWidth1280 && okReport.reasons.isEmpty)

    let narrowWinReport = DisplayLayoutGuard.evaluate(
      stageManagerEnabled: false, displays: [mainWide, narrowSecondary],
      windowFrame: CGRect(x: 1800, y: 50, width: 600, height: 500))
    check(
      "window on <1280pt display triggers warn with display_width_below_1280pt",
      narrowWinReport.status == "warn" && narrowWinReport.belowMinWidth1280
        && narrowWinReport.reasons == ["display_width_below_1280pt"])

    let exactReport = DisplayLayoutGuard.evaluate(
      stageManagerEnabled: false, displays: [exact1280])
    check("1280pt display satisfies minimum width", exactReport.status == "ok" && !exactReport.belowMinWidth1280)

    let stageWarn = DisplayLayoutGuard.evaluate(
      stageManagerEnabled: true, displays: [mainWide], strict: false)
    check(
      "Stage Manager enabled produces warn by default",
      stageWarn.status == "warn" && stageWarn.stageManagerEnabled
        && stageWarn.reasons == ["stage_manager_active"])

    let stageStrict = DisplayLayoutGuard.evaluate(
      stageManagerEnabled: true, displays: [narrowSecondary], strict: true)
    check(
      "Stage Manager + narrow display in strict mode produces blocked with both reasons",
      stageStrict.status == "blocked"
        && stageStrict.reasons == ["stage_manager_active", "display_width_below_1280pt"])

    exit(failed ? 1 : 0)
  }
}
