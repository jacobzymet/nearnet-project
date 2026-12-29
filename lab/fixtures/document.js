const SAFE_TAGS = new Set([
  'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'P', 'DIV', 'SPAN', 'UL', 'OL', 'LI',
  'A', 'IMG', 'FIGURE', 'FIGCAPTION', 'STRONG', 'EM', 'CODE', 'PRE', 'BR', 'ARTICLE',
]);
const BLOCKED_SUBTREE_TAGS = new Set(['SCRIPT', 'STYLE', 'IFRAME', 'OBJECT', 'EMBED', 'SVG']);

/* ---------- Inert HTML Sanitizer ---------- */
export function renderInertHtml(container, rawHtml, mediaOrigin, {pendingImages, navigate, isSafeUrl}) {
  container.textContent = '';
  const doc = new DOMParser().parseFromString(String(rawHtml || ''), 'text/html');

  function sanitizeNode(node) {
    if (node.nodeType === Node.TEXT_NODE) return document.createTextNode(node.textContent || '');
    if (node.nodeType !== Node.ELEMENT_NODE) return null;

    const tag = node.tagName.toUpperCase();
    if (!SAFE_TAGS.has(tag)) {
      if (BLOCKED_SUBTREE_TAGS.has(tag)) return null;
      const frag = document.createDocumentFragment();
      for (const child of node.childNodes) {
        const clean = sanitizeNode(child);
        if (clean) frag.appendChild(clean);
      }
      return frag;
    }

    const el = document.createElement(tag.toLowerCase());
    if (node.hasAttribute('id')) {
      const rawId = node.getAttribute('id');
      if (rawId && !document.getElementById(rawId)) el.setAttribute('id', rawId);
    }
    if (node.hasAttribute('class')) el.setAttribute('class', node.getAttribute('class'));

    if (tag === 'IMG') {
      const src = node.getAttribute('src') || '';
      if (isSafeUrl(src)) {
        const actualSrc = src.startsWith('/') ? mediaOrigin + src : src;
        const pending = new Promise((resolve) => {
          const settle = () => {
            pendingImages.delete(pending);
            resolve();
          };
          el.addEventListener('load', settle, { once: true });
          el.addEventListener('error', settle, { once: true });
        });
        pendingImages.add(pending);
        el.setAttribute('src', actualSrc);
      }
      if (node.hasAttribute('alt')) el.setAttribute('alt', node.getAttribute('alt'));
    } else if (tag === 'A') {
      const href = node.getAttribute('href') || '';
      if (isSafeUrl(href)) {
        el.setAttribute('href', href);
        if (node.getAttribute('data-prefetch') === 'safe') el.setAttribute('data-prefetch', 'safe');
        if (href.startsWith('/')) {
          el.addEventListener('click', (ev) => {
            ev.preventDefault();
            navigate('earth.test', href);
          });
        }
      }
    }

    for (const child of node.childNodes) {
      const clean = sanitizeNode(child);
      if (clean) el.appendChild(clean);
    }
    return el;
  }

  for (const child of doc.body.childNodes) {
    const clean = sanitizeNode(child);
    if (clean) container.appendChild(clean);
  }
}
