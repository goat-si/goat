// The title and links of a page for tab.crawl(), read-only. The page can forge what it answers, so the cell asks the host whose page it is.
(function (spec) {
  const files = /\.(7z|apk|avi|bin|csv|deb|dmg|docx?|epub|exe|gif|gz|ico|ics|iso|jpe?g|json|mov|mp[34]|msi|ods|odt|pdf|pkg|png|pptx?|rar|rpm|rss|svg|tar|tgz|wav|webm|webp|woff2?|xlsx?|xml|zip)$/i;
  // A link is followed by loading it, and a site can act on that. Too much is left out and not too little: the answer names them.
  const leaves = /(^| )((log|sign) ?(out|off)|unsubscribe|opt ?out|deactivate|impersonate)( |$)|로그아웃|탈퇴/;
  const verbs = '(un)?(accept|add|approve|archive|ban|block|buy|cancel|checkout|clear|clone|confirm|decline|delete|destroy|disable|dismiss|down ?vote|enable|follow|join|leave|like|mark|merge|mute|order|pay|pin|publish|purchase|reject|remove|report|reset|restore|revoke|share|spam|star|subscribe|trash|up ?vote|vote|watch)';
  const acts = new RegExp('^' + verbs + '( (all|now|item|this|to (cart|basket|bag|wishlist)))?$|^삭제$');
  const starts = new RegExp('^' + verbs);
  const words = (text) => text.replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase().replace(/[^a-z가-힣]+/g, ' ').trim();
  const isAction = (link, to) => {
    const named = [link.innerText, link.title, link.getAttribute('aria-label'), ...Array.from(link.querySelectorAll('img, [title], [aria-label], svg title'), (el) => [el.getAttribute('alt') || el.getAttribute('title') || el.getAttribute('aria-label') || el.textContent])].flat()
      .map((text) => words(text ?? ''));
    const parts = to.pathname.split('/').map((part) => part.replace(/\.\w+$/, ''));
    const params = Array.from(to.searchParams).filter(([name]) => !/^(q|query|s|search|keywords?|term)$/i.test(name));
    if ([...named, ...parts.map(words), ...params.flat().map(words)].some((text) => leaves.test(text))) return true;
    // A one-time key stands in links that change something.
    if (params.some(([name]) => /nonce|csrf|xsrf|authenticity|sesskey|token/i.test(name))) return true;
    if (params.some(([name, value]) => starts.test(words(name)) || /^(delete|remove|destroy|trash|cancel)$/.test(words(value)) || (/^(action|act|do|op|cmd|task|mode)$/i.test(name) && starts.test(words(value))))) return true;
    if (named.some((text) => acts.test(text) || /^(remove|delete) .*(cart|basket|bag|list|account|this)( |$)/.test(text))) return true;
    if (parts.some((part, at) => /^\d+$/.test(part) && acts.test(words(parts[at + 1] ?? '')))) return true;
    // A manual has pages about these words.
    if (parts.some((part) => /^(docs?|documentation|guides?|help|learn|manual|reference|api|wiki|blog|articles?|tutorials?|kb|support)$/i.test(part))) return false;
    return parts.some((part, at) => acts.test(words(part)) && !part.includes('-') || /^[a-z]+(_|[A-Z])/.test(part) && starts.test(words(part)) || acts.test(words(part + ' ' + (parts[at + 1] ?? ''))) || /^cart add/.test(words(part + ' ' + (parts[at + 1] ?? ''))));
  };
  const read = () => {
    const links = new Map();
    let size = 0, more = 0;
    for (const el of document.querySelectorAll(spec.links)) {
      const link = el.closest('a[href]') ?? el.querySelector('a[href]');
      if (!link || typeof link.href !== 'string' || !/^https?:$/.test(link.protocol) || link.username || link.password) continue;
      const to = new URL(link.href);
      // Some sites keep the address of a page after the hash.
      if (!/^#!?\//.test(to.hash)) to.hash = '';
      for (const name of Array.from(to.searchParams.keys())) if (/^(utm_.*|fbclid|gclid)$/.test(name)) to.searchParams.delete(name);
      if (!links.has(to.href)) {
        // The answer has to fit in what a page may return.
        if (to.href.length > 500 || links.size >= spec.maxLinks || size > 30000) { more += 1; continue; }
        size += to.href.length + 30;
      }
      const kind = isAction(link, to) ? 'looks_like_action' : files.test(to.pathname) || link.hasAttribute('download') ? 'file' : '';
      links.set(to.href, links.get(to.href) || kind);
    }
    return [Array.from(links), more];
  };
  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  return (async () => {
    try { document.querySelector(spec.links); } catch (_) { return ['invalid_selector']; }
    // A page can draw its content after it has loaded. It is read when nothing was added for a while.
    const end = performance.now() + spec.waitMs;
    for (let was = '', still = 0; still < 4 && performance.now() < end;) {
      const now = [document.readyState, document.links.length, document.body?.textContent.length].join(' ');
      still = now === was && document.readyState !== 'loading' ? still + 1 : 0;
      was = now;
      await pause(100);
    }
    return ['ok', document.URL, document.title.slice(0, 300), ...read()];
  })();
})
