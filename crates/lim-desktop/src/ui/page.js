// Run in every page Lim draws, before the page's own scripts. It tells the
// window what is selected and highlights the words commented on. Nothing it
// posts can do more than show text in the window.
(() => {
  const post = (message) => window.ipc.postMessage(message);
  // Left out on both sides of a match, so that spacing does not matter.
  const UNSEEN = /[\s\u00ad\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/;
  const strip = (text) => text.split('').filter((c) => !UNSEEN.test(c)).join('');

  // The text of the page, and where each character of it that is seen is.
  const read = () => {
    let full = '';
    let seen = '';
    const at = [];
    if (!document.body) return { full, seen, at };
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (node.parentElement && node.parentElement.closest('script,style,noscript,template')) continue;
      const text = node.data;
      for (let i = 0; i < text.length; i++) {
        if (UNSEEN.test(text[i])) continue;
        seen += text[i];
        at.push({ node, offset: i, full: full.length + i });
      }
      full += text;
    }
    return { full, seen, at };
  };

  let last = '';
  const report = () => {
    const selection = getSelection();
    let message = 'select';
    const quote = selection && !selection.isCollapsed ? selection.toString().trim() : '';
    if (quote && selection.rangeCount) {
      const range = selection.getRangeAt(0);
      const { full, at } = read();
      // The first character seen that is not before this point.
      const from = () => {
        let low = 0;
        let high = at.length;
        while (low < high) {
          const middle = (low + high) >> 1;
          if (range.comparePoint(at[middle].node, at[middle].offset) < 0) low = middle + 1;
          else high = middle;
        }
        return low;
      };
      const first = from();
      const start = first < at.length ? at[first].full : full.length;
      const end = start + range.toString().length;
      const spaced = (text) => text.replace(/\s+/g, ' ');
      message += JSON.stringify({
        quote: spaced(quote).slice(0, 1000),
        prefix: spaced(full.slice(Math.max(0, start - 200), start)).slice(-32),
        suffix: spaced(full.slice(end, end + 200)).slice(0, 32),
      });
    }
    if (message !== last) {
      last = message;
      post(message);
    }
  };

  let down = false;
  let timer;
  const later = () => {
    clearTimeout(timer);
    timer = setTimeout(report, 150);
  };
  addEventListener('keydown', (e) => { if (e.key === 'Escape') post('escape'); }, true);
  addEventListener('mousedown', () => { down = true; post('pressed'); }, true);
  // Not while dragging: the box beside the page would move it under the pointer.
  addEventListener('mouseup', () => { down = false; later(); }, true);
  document.addEventListener('selectionchange', () => { if (!down) later(); });

  let marks = [];
  let strong = '';
  const sheet = () => {
    if (sheet.added) return;
    const css = new CSSStyleSheet();
    css.replaceSync(
      '::highlight(lim-comment){background-color:rgba(224,122,16,.25)}' +
      '::highlight(lim-picked){background-color:rgba(224,122,16,.55)}');
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, css];
    sheet.added = true;
  };

  // Where the quote of a mark is: of the places it is said, the one with the
  // most of the same text around it.
  const find = (page, mark) => {
    const quote = strip(mark.quote);
    if (!quote) return null;
    const before = strip(mark.prefix);
    const after = strip(mark.suffix);
    let best = null;
    for (let i = page.seen.indexOf(quote); i >= 0; i = page.seen.indexOf(quote, i + 1)) {
      let score = 0;
      while (score < before.length && score < i &&
             page.seen[i - 1 - score] === before[before.length - 1 - score]) score++;
      let more = 0;
      while (more < after.length && page.seen[i + quote.length + more] === after[more]) more++;
      if (!best || score + more > best.score) best = { i, score: score + more };
    }
    if (!best) return null;
    const first = page.at[best.i];
    const final = page.at[best.i + quote.length - 1];
    const range = document.createRange();
    range.setStart(first.node, first.offset);
    range.setEnd(final.node, final.offset + 1);
    return range;
  };

  const paint = (scroll) => {
    if (!window.CSS || !CSS.highlights) return;
    CSS.highlights.delete('lim-comment');
    CSS.highlights.delete('lim-picked');
    if (!marks.length) return;
    sheet();
    const page = read();
    const plain = [];
    const picked = [];
    for (const mark of marks) {
      const range = find(page, mark);
      if (range) (mark.strong ? picked : plain).push(range);
    }
    CSS.highlights.set('lim-comment', new Highlight(...plain));
    CSS.highlights.set('lim-picked', new Highlight(...picked));
    if (scroll && picked.length) {
      const box = picked[0].getBoundingClientRect();
      if (box.top < 0 || box.bottom > innerHeight) {
        picked[0].startContainer.parentElement.scrollIntoView({ block: 'center' });
      }
    }
  };

  Object.defineProperty(window, '__limMark', {
    value: (next) => {
      marks = next;
      const now = JSON.stringify(next.filter((mark) => mark.strong));
      const moved = now !== strong;
      strong = now;
      paint(moved);
    },
  });

  // A page may draw its text by script, after Lim has asked.
  addEventListener('load', () => {
    let again;
    new MutationObserver(() => {
      if (!marks.length) return;
      clearTimeout(again);
      again = setTimeout(() => paint(false), 300);
    }).observe(document.body, { childList: true, subtree: true, characterData: true });
    post('ready');
  });
})();
