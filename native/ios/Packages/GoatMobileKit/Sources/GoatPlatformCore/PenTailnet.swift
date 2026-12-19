import Foundation
#if canImport(Darwin)
import Darwin
#endif

/// Whether an interface of this device holds a Tailscale address: the native form of the Go phone client's
/// LocalTailnet (deleted in mobile Pen L3-B), for the direct-versus-relay re-race. False is a hint, not proof: a VPN may hide its addresses.
public enum PenTailnet {
  /// 100.64.0.0/10 or fd7a:115c:a1e0::/48; an IPv4-mapped IPv6 address is read as its IPv4 address, as Go's Unmap does.
  public static func isTailnetAddress(_ bytes: [UInt8]) -> Bool {
    var address = bytes
    if address.count == 16, address[0..<10].allSatisfy({ $0 == 0 }), address[10] == 0xff, address[11] == 0xff {
      address = Array(address[12..<16])
    }
    if address.count == 4 { return address[0] == 100 && (address[1] & 0xc0) == 0x40 }
    if address.count == 16 { return address.starts(with: [0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0]) }
    return false
  }

  public static func localTailnet() -> Bool {
    var head: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&head) == 0 else { return false }
    defer { freeifaddrs(head) }
    var cursor = head
    while let entry = cursor {
      defer { cursor = entry.pointee.ifa_next }
      guard let addr = entry.pointee.ifa_addr else { continue }
      let bytes: [UInt8]
      switch Int32(addr.pointee.sa_family) {
      case AF_INET:
        bytes = addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { sin in
          withUnsafeBytes(of: sin.pointee.sin_addr) { Array($0) }
        }
      case AF_INET6:
        bytes = addr.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { sin6 in
          withUnsafeBytes(of: sin6.pointee.sin6_addr) { Array($0) }
        }
      default:
        continue
      }
      if isTailnetAddress(bytes) { return true }
    }
    return false
  }
}
