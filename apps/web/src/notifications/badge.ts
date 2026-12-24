// P5-N: the dock / taskbar badge. v1 setNotificationBadge (apps/web/src/threadNotifications.ts:42-82 @ 916b5ccc1b2),
// ported for GOAT 2's desktop bridge (window.goat2Desktop, apps/desktop/src/preload.cts): Windows gets a drawn PNG overlay,
// macOS and Linux the count; in a browser the favicon carries it. GOAT 2 shows the inbox count (PRD part6/health.md 알림:
// "배지 숫자 = 인박스 숫자"), v1 showed its unseen notifications. With "Only my agents" it is the
// person's own part of that number (needsYouBadge.ts).
let originalFavicon: HTMLLinkElement | undefined;
let badgeFavicon: HTMLLinkElement | undefined;
let shown: number | null = null;
const listeners = new Set<(count: number) => void>();
export function watchNotificationBadge(listener: (count: number) => void): () => void {
  listeners.add(listener);
  listener(shown ?? 0);
  return () => { listeners.delete(listener); };
}

export function setNotificationBadge(count: number) {
  if (count === shown) return;
  shown = count;
  for (const listener of listeners) listener(count);
  const bridge = window.goat2Desktop;
  let image: string | null = null;
  if (count > 0 && (!bridge || bridge.platform === "win32")) {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 64;
    const context = canvas.getContext("2d");
    if (context) {
      context.fillStyle = "#e5484d";
      context.beginPath();
      context.arc(32, 32, 28, 0, Math.PI * 2);
      context.fill();
      context.fillStyle = "white";
      context.font = "600 " + (count > 9 ? 30 : 40) + 'px "Segoe UI", sans-serif';
      context.textAlign = "center";
      context.textBaseline = "middle";
      context.fillText(count > 9 ? "9+" : String(count), 32, 34);
      image = canvas.toDataURL("image/png");
    }
  }
  if (!bridge) {
    if (image) {
      if (!badgeFavicon) {
        originalFavicon = document.querySelector<HTMLLinkElement>('link[rel="icon"]') ?? undefined;
        badgeFavicon = document.createElement("link");
        badgeFavicon.rel = "icon";
        badgeFavicon.type = "image/png";
        badgeFavicon.setAttribute("sizes", "64x64");
        originalFavicon?.remove();
        document.head.append(badgeFavicon);
      }
      badgeFavicon.href = image;
    } else if (badgeFavicon) {
      badgeFavicon.remove();
      badgeFavicon = undefined;
      if (originalFavicon) document.head.append(originalFavicon);
      originalFavicon = undefined;
    }
  }
  void bridge?.setNotificationBadge({ count, image }).catch(() => undefined);
}
