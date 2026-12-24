// The standard outlined button for Media. The Media page sits outside the scoped v1 styles (v1-css-scope.js), so the
// button brings its own boundary; display: contents keeps it out of the layout around it.
import type { ComponentProps } from "react";
import { V1Boundary } from "../V1Boundary.tsx";
import { Button } from "../components/ui/button.tsx";
import { cn } from "../lib/utils.ts";

export function MediaButton({ className, ...props }: ComponentProps<typeof Button>) {
  return (
    <V1Boundary style={{ display: "contents" }}>
      <Button variant="outline" size="compact" className={cn("sm:text-[max(12px,0.75rem)]", className)} {...props} />
    </V1Boundary>
  );
}
