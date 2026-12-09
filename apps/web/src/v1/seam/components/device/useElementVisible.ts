import { useCallback, useState } from "react";

/**
 * Whether an element is on screen (intersects the viewport with a non-zero area). A device preview
 * in a collapsed or hidden panel reads false, so its stream stops (0 fps) until it shows again.
 * Without IntersectionObserver (tests, old engines) the element counts as visible.
 */
export function useElementVisible(): readonly [boolean, (element: Element) => () => void] {
  const [visible, setVisible] = useState(true);
  const observe = useCallback((element: Element) => {
    if (typeof IntersectionObserver === "undefined") return () => {};
    const observer = new IntersectionObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (entry) setVisible(entry.isIntersecting && entry.intersectionRect.width > 0 && entry.intersectionRect.height > 0);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      setVisible(true);
    };
  }, []);
  return [visible, observe] as const;
}
