import { readLocalApi } from "~/localApi";
import { webT } from "../i18n/index.ts";

let pendingConfirmations = 0;

export function isTerminalCloseConfirmPending(): boolean {
  return pendingConfirmations > 0;
}

export async function confirmTerminalClose(
  labels: readonly [string, ...string[]],
): Promise<boolean> {
  const localApi = readLocalApi();
  if (!localApi) return true;
  pendingConfirmations += 1;
  try {
    return await localApi.dialogs.confirm(
      labels.length === 1
        ? webT("appError.closeTerminalOne", { name: labels[0] })
        : webT("appError.closeTerminalOther", {
            count: labels.length,
            names: labels.map((label) => `"${label}"`).join(", "),
          }),
      { variant: "destructive" },
    );
  } catch {
    return false;
  } finally {
    pendingConfirmations -= 1;
  }
}
