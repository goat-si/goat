# Strip browser URL userinfo and reject duplicate MCP HTTP headers

The macOS reports #5745 and #5751 used nightly `41e5670357fa`. The fix branch
is based on `868bcae59b7c`.

- Browser URL normalization strips userinfo before navigation. The desktop
  also strips it from observed navigation, failed loads, downloads, and
  links emitted to the renderer. The web client sanitizes tab updates and
  rewrites an older persisted tab catalog during migration.
- The MCP settings form and host gateway compare HTTP header names
  case-insensitively. The gateway skips existing invalid HTTP configurations
  during resolution. Stdio environment keys remain case-sensitive.

## Verification

- The Chromium browser component suite verifies navigation, the visible
  address, and the copied value using synthetic userinfo. A separate
  Chromium fixture run showed the cleaned address and clipboard value
  and confirmed the MCP form refused submission with case-variant headers.
- Web unit coverage checks tab storage migration and HTTP versus stdio key
  handling. The normalizers omit raw parse exceptions because Node attaches
  the original URL to those errors. The 31 focused web tests, 1,775 shared-package
  tests, 1,828 desktop tests (5 skipped), and 61 Rust gateway tests passed.
  Rust formatting and gateway Clippy passed.
- NOT RUN: the packaged macOS app. Browser component coverage ran on Linux.
