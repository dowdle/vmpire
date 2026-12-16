// Upload progress for the ISO form (kept out of the pages for the
// Content-Security-Policy).
document.addEventListener("htmx:xhr:progress", (e) => {
  const p = document.getElementById("upload-progress");
  if (p && e.detail.lengthComputable) {
    p.hidden = false;
    p.value = (e.detail.loaded / e.detail.total) * 100;
  }
});
document.addEventListener("htmx:afterRequest", () => {
  const p = document.getElementById("upload-progress");
  if (p) { p.hidden = true; p.value = 0; }
});

// Clear an add form (data-clear-after="#list") once the addition worked.
document.addEventListener('htmx:afterSwap', (e) => {
  const form = e.detail.requestConfig && e.detail.requestConfig.elt;
  if (!form || !form.dataset || !form.dataset.clearAfter) return;
  if (!document.querySelector(form.dataset.clearAfter + ' .notice.error')) form.reset();
});

// Graphs: the values at the pointer.
(() => {
  const tip = document.createElement('div');
  tip.className = 'tip';
  tip.hidden = true;
  const cross = document.createElement('div');
  cross.className = 'cross';
  document.body.append(tip);
  let last = null;
  const hide = () => { tip.hidden = true; cross.remove(); };
  const show = (target, x, y) => {
    const plot = target && target.closest && target.closest('.plot[data-points]');
    if (!plot) return hide();
    const box = plot.getBoundingClientRect();
    const at = (x - box.left) / box.width * 300;
    const points = JSON.parse(plot.dataset.points);
    if (!points.length) return hide();
    const p = points.reduce((a, b) => Math.abs(b[0] - at) < Math.abs(a[0] - at) ? b : a);
    const names = plot.dataset.names.split(',');
    tip.replaceChildren();
    p[2].forEach((v, i) => {
      const row = document.createElement('div');
      const value = document.createElement('strong');
      value.textContent = v;
      if (names.length > 1) {
        const key = document.createElement('i');
        key.className = 's' + (i + 1);
        row.append(key, value, ' ' + names[i]);
      } else {
        row.append(value);
      }
      tip.append(row);
    });
    const time = document.createElement('div');
    time.className = 'muted';
    time.textContent = p[1];
    tip.append(time);
    plot.append(cross);
    cross.style.left = (p[0] / 3) + '%';
    tip.hidden = false;
    const left = x + 14 + tip.offsetWidth > window.innerWidth ? x - 14 - tip.offsetWidth : x + 14;
    tip.style.left = left + 'px';
    tip.style.top = (y + 14) + 'px';
  };
  document.addEventListener('pointermove', (e) => { last = [e.clientX, e.clientY]; show(e.target, ...last); });
  document.addEventListener('scroll', hide, { passive: true });
  // a graph drawn again under the pointer
  document.addEventListener('htmx:afterSwap', () => {
    if (last && !tip.hidden) show(document.elementFromPoint(...last), ...last);
  });
})();
