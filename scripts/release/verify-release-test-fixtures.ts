export function makeValidInfoPlistXml(
  version: string,
  sha: string,
  bundleId: string,
  extra = "",
): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>${bundleId}</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>GOAT2Commit</key>
  <string>${sha}</string>
  <key>GOAT2Dirty</key>
  <false/>
  <key>NSMicrophoneUsageDescription</key>
  <string>GOAT 2 uses this Mac&apos;s microphone for voice input.</string>
  ${extra}
</dict>
</plist>`;
}


export const VALID_ENTITLEMENTS_XML = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>com.apple.security.cs.allow-jit</key><true/>
  <key>com.apple.security.device.audio-input</key><true/>
</dict>
</plist>`;
