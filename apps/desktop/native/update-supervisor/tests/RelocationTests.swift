import Foundation

@main struct RelocationTests {
  static func main() {
    func check(_ actual: RelocationDecision, _ expected: RelocationDecision) {
      precondition(actual == expected, "expected \(expected), got \(actual)")
      print("ok \(expected)")
    }
    let original = "/Applications/GOAT.app"
    check(relocationDecision(original: original, current: original, identityMatches: true, sameDevice: true, writable: true), .unchanged)
    check(relocationDecision(original: original, current: "/Users/test/Apps/New.app", identityMatches: true, sameDevice: true, writable: true), .relocate)
    check(relocationDecision(original: original, current: "/Applications/New.app", identityMatches: true, sameDevice: true, writable: true), .relocate)
    check(relocationDecision(original: original, current: "/Users/test/.Trash/GOAT.app", identityMatches: true, sameDevice: true, writable: true), .unchanged)
    check(relocationDecision(original: original, current: "/private/var/folders/x/AppTranslocation/a/d/GOAT.app", identityMatches: true, sameDevice: true, writable: true), .unchanged)
    check(relocationDecision(original: original, current: "/Users/test/Apps/GOAT", identityMatches: true, sameDevice: true, writable: true), .unchanged)
    check(relocationDecision(original: original, current: "/Users/test/Apps/GOAT.app", identityMatches: false, sameDevice: true, writable: true), .unchanged)
    check(relocationDecision(original: original, current: "/Users/test/Apps/GOAT.app", identityMatches: true, sameDevice: false, writable: true), .refuseSwap)
    check(relocationDecision(original: original, current: "/Users/test/Apps/GOAT.app", identityMatches: true, sameDevice: true, writable: false), .refuseSwap)
    precondition(relocatedSibling(originalSibling: "/Applications/.GOAT.app.goat2-update-new-abc", oldTarget: original, newTarget: "/Users/test/New.app") == "/Users/test/.New.app.goat2-update-new-abc")
    print("ok sibling naming")
    precondition(relocatedRelaunch("/Applications/GOAT.app/Contents/MacOS/GOAT", oldTarget: original, newTarget: "/Apps/New.app") == "/Apps/New.app/Contents/MacOS/GOAT")
    print("ok relaunch mapping")
  }
}
