import { bool, canonical, num, str, type Expected, type Fields, type KernelRules } from "./types.ts";

const HEADER_BYTES = 8;
const IDLE: Fields = { phase: "idle", declared: 0, produced: 0 };

/** Reads the 8 header bytes from their hex text; missing bytes read as zero. */
function header(args: Fields): { magic: boolean; tag: number; flags: number; declared: number } {
  const hex = str(args, "header").padEnd(2 * HEADER_BYTES, "0");
  const byte = (i: number): number => Number.parseInt(hex.slice(2 * i, 2 * i + 2), 16);
  return {
    magic: str(args, "header").startsWith("5a31"),
    tag: byte(2),
    flags: byte(3),
    declared: byte(4) * 2 ** 24 + byte(5) * 2 ** 16 + byte(6) * 2 ** 8 + byte(7),
  };
}

function parse(config: Fields, args: Fields): Expected {
  const refuse = (out: string): Expected => ({ out, post: IDLE });
  const { magic, tag, flags, declared } = header(args);
  const [mode, size] = [str(args, "mode"), num(args, "size")];
  if (size < HEADER_BYTES) return refuse(mode === "off" && magic ? "not_negotiated" : "truncated");
  if (!magic) return refuse("invalid_header");
  if (mode === "off") return refuse("not_negotiated");
  if (flags !== 0 || tag > 2) return refuse("invalid_header");
  if (tag === 2 && mode !== "dict") return refuse("not_negotiated");
  if (declared > Math.min(num(args, "max"), num(config, "cap"))) return refuse("too_large");
  if (tag === 0 && size - HEADER_BYTES !== declared) return refuse("invalid_header");
  return { out: "ok", post: { phase: tag === 0 ? "idle" : "decoding", declared, produced: 0 } };
}

function outbound(config: Fields, args: Fields): string {
  const [mode, raw] = [str(args, "mode"), num(args, "raw")];
  const worthIt = raw >= (mode === "raw" ? 512 : 64) && num(args, "packed") + HEADER_BYTES < raw;
  if (mode === "off" || !bool(args, "compressible") || !worthIt || raw > num(config, "cap")) return "plain";
  return mode === "raw" ? "zstd_raw" : "zstd_dict";
}

export const wsZ1Codec: KernelRules = {
  model: "WsZ1Codec",
  initial: () => IDLE,
  step({ config, prev, event: { action, args } }) {
    const [phase, declared, produced] = [str(prev, "phase"), num(prev, "declared"), num(prev, "produced")];
    const failed: Expected = { out: "bad_compression", post: { ...prev, phase: "failed" } };
    switch (action) {
      case "encode":
        return { out: num(args, "len") > num(config, "cap") ? "too_large" : "ok", post: prev };
      case "parse":
        return parse(config, args);
      case "outbound":
        return { out: outbound(config, args), post: prev };
      case "chunk":
        if (phase === "idle") return undefined;
        if (phase === "failed" || produced + num(args, "n") > declared) return failed;
        return { out: "accepted", post: { ...prev, produced: produced + num(args, "n") } };
      case "finish":
        if (phase === "idle") return undefined;
        return phase === "failed" || produced !== declared
          ? failed
          : { out: "complete", post: { ...prev, phase: "idle" } };
      default:
        return undefined;
    }
  },
  invariants: {
    OutputWithinDeclared: ({ event }) => num(event.post, "produced") <= num(event.post, "declared"),
    DeclaredWithinCap: ({ config, event }) =>
      num(event.post, "declared") <= num(config, "cap") &&
      (event.action !== "parse" || event.out !== "ok" || num(event.post, "declared") <= num(event.args, "max")),
    CompleteIsExact: ({ event }) =>
      event.out !== "complete" || num(event.post, "produced") === num(event.post, "declared"),
    NoForbiddenCompression: ({ event }) =>
      event.action !== "outbound" || event.out === "plain" || bool(event.args, "compressible"),
    /** The parsed fields the model reads, and an encoded header, must be what the bytes say. */
    ParsedFieldsMatch: ({ event: { action, args, out } }) => {
      const bytes = header(action === "parse" || action === "encode" ? args : { header: "" });
      if (action === "parse") {
        const { magic, tag, flags, declared } = args;
        return canonical({ ...bytes }) === canonical({ magic, tag, flags, declared } as Fields);
      }
      if (action !== "encode" || out !== "ok") return true;
      return bytes.magic && bytes.flags === 0 && bytes.tag === num(args, "tag") && bytes.declared === num(args, "len");
    },
  },
};
