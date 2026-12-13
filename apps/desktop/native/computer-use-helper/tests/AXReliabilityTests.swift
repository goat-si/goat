// Pure checks of AXReliability.swift: secure field fail-closed gates, range clamping,
// silent AXValue readback verdicts, and AXMenubarShortcuts modifier decoding.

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
struct AXReliabilityTests {
  static func main() {
    // 1. Secure field fail-closed checks (role + subrole + unreadable AXTextField subrole).
    check(
      "AXSecureTextField role fails closed",
      AXStructuredTextReader.isSecureOrUnknown(
        role: "AXSecureTextField", subrole: nil, subroleReadable: true))
    check(
      "AXTextField with AXSecureTextField subrole fails closed",
      AXStructuredTextReader.isSecureOrUnknown(
        role: "AXTextField", subrole: "AXSecureTextField", subroleReadable: true))
    check(
      "AXTextField with unreadable subrole fails closed",
      AXStructuredTextReader.isSecureOrUnknown(
        role: "AXTextField", subrole: nil, subroleReadable: false))
    check(
      "AXUnknown role fails closed",
      AXStructuredTextReader.isSecureOrUnknown(role: "AXUnknown", subrole: nil, subroleReadable: true))
    check(
      "AXTextField with readable non-secure subrole is allowed",
      !AXStructuredTextReader.isSecureOrUnknown(
        role: "AXTextField", subrole: "AXSearchField", subroleReadable: true))
    check(
      "AXTextArea is allowed",
      !AXStructuredTextReader.isSecureOrUnknown(
        role: "AXTextArea", subrole: nil, subroleReadable: true))

    // 2. Character range clamping.
    let (r1, t1) = AXStructuredTextReader.clampedRange(location: 0, length: 100_000, totalCharacters: 100_000)
    check(
      "range clamps to maxCharacters and sets truncated",
      r1.location == 0 && r1.length == AXStructuredTextReader.maxCharacters && t1)
    let (r2, t2) = AXStructuredTextReader.clampedRange(location: 5, length: 10, totalCharacters: 15)
    check("in-bounds range is not truncated", r2.location == 5 && r2.length == 10 && !t2)

    // 3. Silent AXValue readback verdicts.
    check(
      "secure field always skips readback",
      AXValueReadback.evaluate(
        before: "a", requested: "b", after: "a", role: "AXTextField",
        isSecure: true, fullWindowTreeUnchanged: true) == .secureSkipped)
    check(
      "idempotent before == requested is idempotentAlreadyEqual",
      AXValueReadback.evaluate(
        before: "", requested: "", after: "", role: "AXTextField",
        isSecure: false, fullWindowTreeUnchanged: true) == .idempotentAlreadyEqual)
    check(
      "CRLF normalized to LF matches on AXTextArea",
      AXValueReadback.evaluate(
        before: "old", requested: "a\r\nb", after: "a\nb", role: "AXTextArea",
        isSecure: false, fullWindowTreeUnchanged: false) == .matched)
    check(
      "failed clear (abc -> empty) with unchanged tree detects silentDropUnchanged",
      AXValueReadback.evaluate(
        before: "abc", requested: "", after: "abc", role: "AXTextField",
        isSecure: false, fullWindowTreeUnchanged: true) == .silentDropUnchanged)
    check(
      "formatted value (1000 -> 1,000) classifies as transformedOrDiverged (not silent drop)",
      AXValueReadback.evaluate(
        before: "0", requested: "1000", after: "1,000", role: "AXTextField",
        isSecure: false, fullWindowTreeUnchanged: false) == .transformedOrDiverged)
    check(
      "unchanged value when other tree rows mutated stays transformedOrDiverged",
      AXValueReadback.evaluate(
        before: "abc", requested: "xyz", after: "abc", role: "AXTextField",
        isSecure: false, fullWindowTreeUnchanged: false) == .transformedOrDiverged)

    // 4. AXMenuItemCmdModifiers decoding (inverted bit 3 NoCommand!).
    check("mods=0 includes cmd by default", AXMenubarShortcuts.decodeModifiers(0) == ["cmd"])
    check("mods=1 is cmd+shift", AXMenubarShortcuts.decodeModifiers(1) == ["cmd", "shift"])
    check("mods=8 (NoCommand) has no modifiers", AXMenubarShortcuts.decodeModifiers(8).isEmpty)
    check("mods=12 (NoCommand+Ctrl) is ctrl only", AXMenubarShortcuts.decodeModifiers(12) == ["ctrl"])
    let quit = AXMenubarShortcuts.formatChord(cmdChar: "Q", modifiersBits: 0, virtualKey: nil)
    check("Cmd+Q decoded and blocked", quit.shortcut == "Cmd+Q" && AXMenubarShortcuts.isBlockedShortcut(modifiers: quit.modifiers, key: quit.key))
    let save = AXMenubarShortcuts.formatChord(cmdChar: "s", modifiersBits: 1, virtualKey: nil)
    check("Cmd+Shift+S decoded and allowed", save.shortcut == "Cmd+Shift+S" && !AXMenubarShortcuts.isBlockedShortcut(modifiers: save.modifiers, key: save.key))
    let forceQuit = AXMenubarShortcuts.formatChord(cmdChar: nil, modifiersBits: 2, virtualKey: 53)
    check("Cmd+Option+Escape via virtualKey decoded and blocked", forceQuit.shortcut == "Cmd+Option+Escape" && AXMenubarShortcuts.isBlockedShortcut(modifiers: forceQuit.modifiers, key: forceQuit.key))

    exit(failed ? 1 : 0)
  }
}
