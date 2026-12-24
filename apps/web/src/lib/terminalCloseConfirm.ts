import { readLocalApi } from "~/localApi";
import { uiText } from "./uiText.ts";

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
        ? uiText("appError.closeTerminalOne", { name: labels[0] })
        : uiText("appError.closeTerminalOther", {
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
