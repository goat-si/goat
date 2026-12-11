/**
 * Pure runtime-agnostic host ports injected by Node/Electron or browser environments so
 * `@goat2/browser-core` remains free of `electron` and `node:fs` runtime imports.
 */

export interface CryptoProvider {
  randomBytes(length: number): Uint8Array;
  sha256Hex(input: Uint8Array | string): Promise<string>;
}

export interface FileProvider {
  readBytes(path: string): Promise<Uint8Array>;
  statSize(path: string): Promise<number>;
}

export interface DnsResolver {
  lookupAddresses(hostname: string): Promise<readonly string[]>;
}
