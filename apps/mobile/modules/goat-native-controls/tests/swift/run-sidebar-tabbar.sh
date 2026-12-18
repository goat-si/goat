#!/bin/bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
ios_dir="$here/../../ios"
sdk=$(xcrun --sdk macosx --show-sdk-path)
compiler=$(xcrun --find swiftc)
out="$HOME/.cache/goat2/scratch/goat-native-controls-sidebar-tabbar-swift"
rm -rf "$out"
mkdir -p "$out"
trap 'rm -rf "$out"' EXIT

python3 - "$ios_dir/GoatSidebarTabBarView.swift" "$here/sidebar-tabbar-main.swift" "$out/main.swift" <<'PYTHON'
import sys
from pathlib import Path

source = Path(sys.argv[1]).read_text()
source = source.replace("import ExpoModulesCore\n", "")
stubs = """
public final class AppContext {}
open class ExpoView: UIView {
  public required init(appContext: AppContext? = nil) { super.init(frame: .zero) }
  @available(*, unavailable)
  public required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }
}
final class EventDispatcher {
  var payloads: [[String: Any]] = []
  func callAsFunction(_ payload: [String: Any] = [:]) { payloads.append(payload) }
}
enum GoatNativeControlsModule {
  static var isLegacyPreIos26PreviewEnabled = true
}
"""
tests = Path(sys.argv[2]).read_text()
Path(sys.argv[3]).write_text(source + "\n" + stubs + "\n" + tests)
PYTHON

"$compiler" -target "$(uname -m)-apple-ios16.1-macabi" -sdk "$sdk" \
  -F "$sdk/System/iOSSupport/System/Library/Frameworks" \
  "$out/main.swift" -o "$out/sidebar-tabbar-tests"
"$out/sidebar-tabbar-tests"
