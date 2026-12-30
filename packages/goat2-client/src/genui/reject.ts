export class GenUiReject extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

export function fail(code: string, message: string): never {
  throw new GenUiReject(code, message);
}

/** Renderers key a list by these values, so one list never repeats a value. Same rule and codes as Rust validate_unique. */
export function uniqueBy<T>(code: string, field: string, items: T[], valueOf: (item: T) => string): T[] {
  if (new Set(items.map(valueOf)).size !== items.length) fail(code, field + " must be unique in its list");
  return items;
}
