// The client is built without DOM types; its supported runtimes provide WHATWG URL.
export interface ForgeUrl {
  readonly href: string;
  readonly protocol: string;
  readonly host: string;
  readonly hostname: string;
  readonly port: string;
  pathname: string;
  search: string;
  hash: string;
  readonly origin: string;
  readonly username: string;
  readonly password: string;
  toString(): string;
}

export const URL = (globalThis as unknown as {
  URL: new (input: string | ForgeUrl, base?: string | ForgeUrl) => ForgeUrl;
}).URL;

export function parseUrl(input: string): ForgeUrl | null {
  try {
    return new URL(input);
  } catch {
    return null;
  }
}
