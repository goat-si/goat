// Runs in the page, after the locator script found the element of a screenshot: brings it into view and answers where it
// shows. Only that call sends it, because Desktop takes at most 16,384 characters of script.
const __elementBox = async (only, isVisibleEl) => {
  // The part of it that shows: the window and every container that scrolls or cuts its content take away from it.
  const shown = () => {
    const own = only.getBoundingClientRect();
    const { offsetLeft, offsetTop, width, height } = visualViewport;
    let part = { x: own.left, y: own.top, right: own.right, bottom: own.bottom };
    const cut = (x, y, across, down) => {
      part = { x: Math.max(part.x, x), y: Math.max(part.y, y), right: Math.min(part.right, x + across), bottom: Math.min(part.bottom, y + down) };
    };
    cut(offsetLeft, offsetTop, width, height);
    const styleOf = (el) => getComputedStyle(el);
    // The page itself scrolls for the body, unless the html element has a scroll setting of its own.
    const isPage = (el) => el === document.documentElement || (el === document.body && styleOf(document.documentElement).overflowX === 'visible');
    let { position } = styleOf(only);
    for (let el = only; position !== 'fixed' && (el = el.assignedSlot ?? el.parentElement ?? el.getRootNode().host);) {
      const style = styleOf(el);
      // An element with a place of its own is cut only from the container that gives it the place.
      if (isPage(el) || (position === 'absolute' && style.position === 'static' && style.transform === 'none')) continue;
      position = style.position;
      if (el.offsetWidth === undefined || /^(inline|contents)$/.test(style.display)) continue;
      const outer = el.getBoundingClientRect();
      const [wide, high] = [outer.width / el.offsetWidth || 1, outer.height / el.offsetHeight || 1];
      if (style.overflowX !== 'visible') cut(outer.left + el.clientLeft * wide, part.y, el.clientWidth * wide, Infinity);
      if (style.overflowY !== 'visible') cut(part.x, outer.top + el.clientTop * high, Infinity, el.clientHeight * high);
    }
    const whole = Math.abs(part.right - part.x - own.width) <= 1 && Math.abs(part.bottom - part.y - own.height) <= 1;
    return { x: part.x, y: part.y, right: part.right, bottom: part.bottom, whole, place: [own.left, own.top, own.width, own.height].join(' ') };
  };
  let part = shown();
  // In the middle it is clear of a bar that stays at an edge. What does not fit is shown from its start.
  for (const at of ['center', 'start']) {
    if (!part.whole) only.scrollIntoView({ block: at, inline: at, behavior: 'instant' });
    part = shown();
  }
  // It is measured when it has stopped moving. A picture that loads late or an animation moves it.
  let moving = true;
  for (const end = performance.now() + 1000; moving && performance.now() < end;) {
    const was = shown().place;
    await new Promise((resolve) => setTimeout(resolve, 100));
    part = shown();
    moving = part.place !== was;
  }
  const [x, y] = [Math.floor(part.x), Math.floor(part.y)];
  const [width, height] = [Math.ceil(part.right) - x, Math.ceil(part.bottom) - y];
  if (!isVisibleEl(only) || part.right <= part.x || part.bottom <= part.y) return { status: 'missing' };
  return { status: 'ok', box: { x: Math.max(0, x), y: Math.max(0, y), width, height, whole: part.whole, moving } };
};
