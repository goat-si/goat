// One spinner for the bot home: it turns only while it is on screen, the window is visible and motion is allowed
// (v1's observeVisibleAnimation driving visibleSpin.css, the GOAT 2 copy of v1's visible-animate-spin utility, which is
// scoped to [data-v1] and so never reaches this panel), so a running row off screen or in a hidden window costs no frames.
import type { ReactNode } from "react";
import { observeVisibleAnimation } from "../v1/lib/visibleAnimation.ts";
import "./visibleSpin.css";

export function VisibleSpin({ children, ...data }: { readonly children: ReactNode } & { readonly [key: `data-${string}`]: string }) {
  return (
    <span
      {...data}
      ref={observeVisibleAnimation}
      aria-hidden="true"
      className="goat2-visible-animate-spin"
      style={{ display: "inline-flex", flexShrink: 0 }}
    >
      {children}
    </span>
  );
}
