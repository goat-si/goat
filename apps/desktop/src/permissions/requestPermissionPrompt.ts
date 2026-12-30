// The helper must request access itself for macOS to list it in System Settings.

export type ComputerUsePermissionPromptResult =
  | {
      readonly outcome: "requested";
      readonly bundleId: string;
      readonly helperPath: string;
      readonly accessibility: boolean;
      readonly screenRecording: boolean;
      readonly otherCopies: readonly string[];
    }
  | { readonly outcome: "no_helper"; readonly standaloneHost: boolean }
  | { readonly outcome: "helper_unreachable" }
  | { readonly outcome: "unsupported" }
  | { readonly outcome: "host_unavailable" };

const MAX_TEXT = 4096;
const MAX_COPIES = 16;

function boundedText(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 && value.length <= MAX_TEXT ? value : null;
}

export function parsePermissionPromptResult(raw: unknown): ComputerUsePermissionPromptResult {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return { outcome: "host_unavailable" };
  const r = raw as Record<string, unknown>;
  switch (r["outcome"]) {
    case "requested": {
      const bundleId = boundedText(r["bundleId"]);
      const helperPath = boundedText(r["helperPath"]);
      const copies = r["otherCopies"];
      if (
        bundleId === null ||
        helperPath === null ||
        typeof r["accessibility"] !== "boolean" ||
        typeof r["screenRecording"] !== "boolean" ||
        !Array.isArray(copies) ||
        copies.length > MAX_COPIES ||
        !copies.every((c) => boundedText(c) !== null)
      ) {
        return { outcome: "host_unavailable" };
      }
      return {
        outcome: "requested",
        bundleId,
        helperPath,
        accessibility: r["accessibility"],
        screenRecording: r["screenRecording"],
        otherCopies: copies as string[],
      };
    }
    case "no_helper":
      return typeof r["standaloneHost"] === "boolean"
        ? { outcome: "no_helper", standaloneHost: r["standaloneHost"] }
        : { outcome: "host_unavailable" };
    case "helper_unreachable":
      return { outcome: "helper_unreachable" };
    case "unsupported":
      return { outcome: "unsupported" };
    default:
      return { outcome: "host_unavailable" };
  }
}

export interface RequestPermissionPromptDeps<E> {
  trustedInvoke(event: E): boolean;
  readonly platform: string;
  requestHost(): Promise<unknown>;
}

export async function requestComputerUsePermissionPrompt<E>(
  event: E,
  deps: RequestPermissionPromptDeps<E>,
): Promise<ComputerUsePermissionPromptResult> {
  if (!deps.trustedInvoke(event)) return { outcome: "unsupported" };
  if (deps.platform !== "darwin") return { outcome: "unsupported" };
  try {
    return parsePermissionPromptResult(await deps.requestHost());
  } catch {
    return { outcome: "host_unavailable" };
  }
}

