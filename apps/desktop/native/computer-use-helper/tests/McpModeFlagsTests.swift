// Pure checks of McpModeFlags, McpReadOnlyPolicy, McpCompactPolicy, and OverlayStatusCopy.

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
struct McpModeFlagsTests {
  static func main() {
    // 1. McpModeFlags parsing.
    let fNone = McpModeFlags.parse(arguments: ["--mcp", "--capability-manifest", "/tmp/m.yaml"])
    check("default flags are false", !fNone.compact && !fNone.readOnly)
    let fBoth = McpModeFlags.parse(arguments: ["--mcp", "--compact", "--read-only"])
    check("parses --compact and --read-only", fBoth.compact && fBoth.readOnly)
    let fAfterDash = McpModeFlags.parse(arguments: ["--mcp", "--", "--read-only", "--compact"])
    check("ignores flags after -- sentinel", !fAfterDash.compact && !fAfterDash.readOnly)

    // 2. McpReadOnlyPolicy strict default-deny allowlist.
    check("allows get_window_state in read-only", McpReadOnlyPolicy.isAllowed(toolName: "get_window_state", rawArguments: Data("{}".utf8)))
    check("allows read_structured_text in read-only", McpReadOnlyPolicy.isAllowed(toolName: "read_structured_text", rawArguments: Data("{\"pid\":42}".utf8)))
    check("allows list_menubar_shortcuts in read-only", McpReadOnlyPolicy.isAllowed(toolName: "list_menubar_shortcuts", rawArguments: Data("{\"pid\":42}".utf8)))
    check("denies click in read-only", !McpReadOnlyPolicy.isAllowed(toolName: "click", rawArguments: Data("{}".utf8)))
    check("denies type_text in read-only", !McpReadOnlyPolicy.isAllowed(toolName: "type_text", rawArguments: Data("{}".utf8)))
    check("denies type_secret in read-only", !McpReadOnlyPolicy.isAllowed(toolName: "type_secret", rawArguments: Data("{}".utf8)))
    check("denies run_steps unconditionally in read-only", !McpReadOnlyPolicy.isAllowed(toolName: "run_steps", rawArguments: Data("{\"steps\":[]}".utf8)))
    check("allows menu_bar_extras operation=system", McpReadOnlyPolicy.isAllowed(toolName: "menu_bar_extras", rawArguments: Data("{\"operation\":\"system\"}".utf8)))
    check("allows menu_bar_extras operation=list", McpReadOnlyPolicy.isAllowed(toolName: "menu_bar_extras", rawArguments: Data("{\"operation\":\"list\",\"pid\":42}".utf8)))
    check("denies menu_bar_extras with item/menu_item/open_handle", !McpReadOnlyPolicy.isAllowed(toolName: "menu_bar_extras", rawArguments: Data("{\"operation\":\"list\",\"item\":\"Wi-Fi\"}".utf8)))
    check("denies menu_bar_extras with unknown operation", !McpReadOnlyPolicy.isAllowed(toolName: "menu_bar_extras", rawArguments: Data("{\"operation\":\"click\"}".utf8)))
    check("denies menu_bar_extras with nil arguments", !McpReadOnlyPolicy.isAllowed(toolName: "menu_bar_extras", rawArguments: nil))

    // 3. McpCompactPolicy preserves safety fields & injects compact_tree.
    var args: [String: Any] = ["pid": 42, "window_id": 7]
    McpCompactPolicy.applyToGetWindowStateArgs(&args)
    check("compact injects compact_tree=true and full_output=false", args["compact_tree"] as? Bool == true && args["full_output"] as? Bool == false)
    check("compact safety keys include snapshot_id and redactRects", McpCompactPolicy.requiredSafetyKeys.contains("snapshot_id") && McpCompactPolicy.requiredSafetyKeys.contains("redactRects"))

    // 4. OverlayStatusCopy panic-chord honesty & Stopping banner.
    let chordCopy = OverlayStatusCopy.format(
      app: "Notes", customStatus: nil, needsYou: false, showBorder: true,
      escEnabled: true, escapeAvailable: true)
    check("shows ⌘⇧Esc panic chord when escEnabled && escapeAvailable", chordCopy.contains("⌘⇧Esc") && !chordCopy.contains("Press Esc"))
    let fallbackCopy = OverlayStatusCopy.format(
      app: "Notes", customStatus: nil, needsYou: false, showBorder: true,
      escEnabled: true, escapeAvailable: false)
    check("falls back to use Stop in GOAT when tap unavailable", fallbackCopy.contains("use Stop in GOAT"))
    let stoppingCopy = OverlayStatusCopy.format(
      app: "Notes", customStatus: nil, needsYou: false, showBorder: true,
      escEnabled: true, escapeAvailable: true, cancelBanner: .stopping(reason: "person_panic_chord"))
    check("renders Stopping banner immediately on cancel", stoppingCopy == "Stopping… (Notes)")

    // Duplicate-key JSON smuggling in menu_bar_extras must fail closed.
    let smuggled = Data(#"{"operation":"open","operation":"list"}"#.utf8)
    check(
      "duplicate operation key in menu_bar_extras is refused",
      !McpReadOnlyPolicy.isAllowed(toolName: "menu_bar_extras", rawArguments: smuggled))
    let extraKey = Data(#"{"operation":"list","extra":"x"}"#.utf8)
    check(
      "unknown extra key in menu_bar_extras is refused",
      !McpReadOnlyPolicy.isAllowed(toolName: "menu_bar_extras", rawArguments: extraKey))
    let cleanList = Data(#"{"operation":"list"}"#.utf8)
    check(
      "single clean operation:list returns canonical args",
      (McpReadOnlyPolicy.sanitizedMenuBarExtrasArguments(rawArguments: cleanList)?["operation"]
        as? String) == "list")

    // 5. NativeManifest refuses excluded macOS script-runner bundle IDs even if listed in YAML.
    let parsed = NativeManifest(text: "# Written by GOAT at each driver start. See ADR-0022.\nversion: 3\nresources:\n  desktop:\n    display: true\n  apps:\n    - bundle_id: \"com.apple.ScriptEditor2\"\n    - bundle_id: \"com.apple.Automator\"\n    - bundle_id: \"com.apple.shortcuts\"\n    - bundle_id: \"com.apple.TextEdit\"\nallow:\n  tools:\n    - \"get_window_state\"\n")
    check("NativeManifest refuses listed script runners and permits TextEdit",
      parsed != nil && ["com.apple.ScriptEditor2", "com.apple.Automator", "com.apple.shortcuts"].allSatisfy { parsed?.permits(bundleID: $0) == false } && parsed?.permits(bundleID: "com.apple.TextEdit") == true)

    exit(failed ? 1 : 0)
  }
}
