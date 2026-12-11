export function fitDeviceFrame(aspect: number, width: number, height: number, rightInset = 0, padding = 0) {
  const availableWidth = Math.max(0, width - rightInset - padding * 2);
  const availableHeight = Math.max(0, height - padding * 2);
  if (availableWidth === 0 || availableHeight === 0) return { width: 0, height: 0 };
  const byHeight = { width: availableHeight * aspect, height: availableHeight };
  return byHeight.width <= availableWidth
    ? byHeight
    : { width: availableWidth, height: availableWidth / aspect };
}
