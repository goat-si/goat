// An icon button with the app's hover hint (the replacement for a native title attribute).
import type { ButtonHTMLAttributes } from "react";
import { HintTooltip } from "../HintTooltip.tsx";

export function HintButton({ hint, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { readonly hint: string }) {
  return (
    <HintTooltip label={hint}>
      <button {...props} />
    </HintTooltip>
  );
}
