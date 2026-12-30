import { useState } from "react";

/** Pause previews with no visible area. Assume visibility when IntersectionObserver is unavailable. */
export function useElementVisible(): readonly [boolean, (element: Element) => () => void] {
  const [visible, setVisible] = useState(true);
  // One stable observe function for the component's life (a ref callback depends on it).
  const [observe] = useState(() => (element: Element) => {
    if (typeof IntersectionObserver === "undefined") return () => {};
    const observer = new IntersectionObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (entry) setVisible(entry.isIntersecting && entry.intersectionRect.width > 0 && entry.intersectionRect.height > 0);
    });
    observer.observe(element);
    return () => observer.disconnect();
  });
  return [visible, observe] as const;
}
