// An icon button with the app's hover hint (the replacement for a native title attribute),
// plus Media Studio's whitelisted bridge to shared web motion primitives.
import "../motion/motion.css";
import "../motion/microMotion.css";
import type { ButtonHTMLAttributes } from "react";
import { HintTooltip } from "../HintTooltip.tsx";
export { MediaRevealFrame, isDocumentReducedMotion } from "../motion/index.ts";
export { MediaButton } from "./MediaButton.tsx";

export function HintButton({ hint, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { readonly hint: string }) {
  return (
    <HintTooltip label={hint}>
      <button {...props} />
    </HintTooltip>
  );
}
