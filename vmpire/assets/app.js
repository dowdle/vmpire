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

// Tabs: <nav class="tabs"> links to #name, and shows the parts of the page
// with data-tab="name". The address keeps the tab, for links, reloads and
// Back. A tab whose parts are not there (a role, or a state) is left out.
(() => {
  const tabsOf = (el) => el.dataset.tab.split(' ');
  const show = () => {
    const nav = document.querySelector('nav.tabs');
    if (!nav) return;
    const parts = [...document.querySelectorAll('[data-tab]')];
    const there = new Set(parts.flatMap(tabsOf));
    const links = [...nav.querySelectorAll('a')];
    links.forEach((a) => { a.hidden = !there.has(a.hash.slice(1)); });
    const shown = links.filter((a) => !a.hidden);
    const here = shown.find((a) => a.hash === location.hash) || shown[0];
    if (!here) return;
    links.forEach((a) => {
      if (a === here) a.setAttribute('aria-current', 'true'); else a.removeAttribute('aria-current');
    });
    parts.forEach((el) => { el.hidden = !tabsOf(el).includes(here.hash.slice(1)); });
  };
  const go = (hash) => { history.replaceState(history.state, '', hash); show(); };
  window.addEventListener('hashchange', show);
  document.addEventListener('htmx:afterSwap', (e) => {
    show();
    const c = e.detail.requestConfig;
    if (!c || c.verb === 'get') return;
    // the answer to a form went to a part on another tab: show that one
    const target = e.detail.target.id && document.getElementById(e.detail.target.id);
    const part = target && target.closest('[data-tab]');
    if (part && part.hidden) return go('#' + tabsOf(part)[0]);
    // data-then="#name": the tab to go to once it worked
    const then = c.elt.dataset && c.elt.dataset.then;
    if (then && target && !target.querySelector('.notice.error')) go(then);
  });
  show();
})();

// A panel that refreshes itself waits while something in it is being
// pressed: replaced between press and release, a button would not be clicked.
(() => {
  let pressed = null, since = 0;
  document.addEventListener('pointerdown', (e) => { pressed = e.target; since = Date.now(); }, true);
  for (const end of ['pointerup', 'pointercancel']) {
    document.addEventListener(end, () => setTimeout(() => { pressed = null; }), true);
  }
  document.addEventListener('htmx:beforeRequest', (e) => {
    const every = (e.detail.elt.getAttribute('hx-trigger') || '').includes('every');
    if (every && pressed && Date.now() - since < 10000 && e.detail.target.contains(pressed)) e.preventDefault();
  });
})();

// A form that makes VMs from a template says only what is so for the one
// chosen: parts with data-for="cloud" are for templates with cloud-init,
// data-for="plain" for the others. The template's note is shown below it.
(() => {
  const fit = (select, changed) => {
    const form = select.form, o = select.selectedOptions[0];
    if (!form || !o || !o.dataset.cloud) return;
    const cloud = o.dataset.cloud === 'true';
    form.querySelectorAll('[data-for]').forEach((el) => { el.hidden = (el.dataset.for === 'cloud') !== cloud; });
    const note = form.querySelector('[data-template-note]');
    if (note && (o.dataset.note || changed)) note.textContent = o.dataset.note;
    // cloud-init needs a user to make, and that is never root
    const box = form.querySelector('input[name=customize]'), user = form.querySelector('input[name=guest_user]');
    if (box) {
      if (cloud) box.checked = true;
      box.required = cloud;
    }
    if (user) {
      if (cloud && user.value === 'root') user.value = '';
      if (!cloud && user.value === '') user.value = 'root';
      user.required = cloud;
    }
  };
  const all = (changed) => document.querySelectorAll('select[name=template]').forEach((s) => fit(s, changed));
  document.addEventListener('change', (e) => { if (e.target.matches && e.target.matches('select[name=template]')) fit(e.target, true); });
  document.addEventListener('htmx:afterSwap', () => all(false));
  all(false);
})();

// The VM list: a pool's VMs are shown when it is opened, which this browser
// remembers, as the list is drawn again every few seconds. The filter shows
// only VMs with its text in their names, with their pools open.
(() => {
  const box = document.getElementById('vm-filter'), list = document.getElementById('vm-table');
  if (!box || !list) return;
  const KEY = 'vmpire-open-pools';
  let open = new Set();
  try { open = new Set(JSON.parse(localStorage.getItem(KEY)) || []); } catch { /* nothing kept */ }
  const keep = () => { try { localStorage.setItem(KEY, JSON.stringify([...open])); } catch { /* only for now */ } };
  const tools = box.closest('.vm-tools'), none = document.getElementById('vm-none');
  const show = () => {
    const text = box.value.trim().toLowerCase();
    const vms = list.querySelectorAll('tr.vm'), pools = list.querySelectorAll('tbody[data-pool]');
    let found = 0;
    vms.forEach((r) => {
      const other = !r.dataset.name.toLowerCase().includes(text);
      r.classList.toggle('other', other);
      if (!other) found += 1;
    });
    pools.forEach((p) => {
      const opened = text ? true : open.has(p.dataset.pool);
      p.hidden = !p.querySelector('tr.vm:not(.other)');
      p.classList.toggle('open', opened);
      const arrow = p.querySelector('.arrow');
      arrow.setAttribute('aria-expanded', String(opened));
      arrow.disabled = !!text;
    });
    tools.hidden = vms.length < 2 && !text;
    tools.querySelectorAll('[data-pools]').forEach((b) => { b.hidden = !pools.length; b.disabled = !!text; });
    none.hidden = !(text && vms.length && !found);
    const table = list.querySelector('table');
    if (table) table.hidden = !none.hidden;
  };
  box.addEventListener('input', show);
  tools.addEventListener('click', (e) => {
    const b = e.target.closest('[data-pools]');
    if (!b) return;
    list.querySelectorAll('tbody[data-pool]').forEach((p) => {
      if (b.dataset.pools === 'open') open.add(p.dataset.pool); else open.delete(p.dataset.pool);
    });
    keep();
    show();
  });
  list.addEventListener('click', (e) => {
    const row = e.target.closest('tr.pool');
    if (!row || e.target.closest('a') || box.value.trim()) return;
    const name = row.parentElement.dataset.pool;
    if (!open.delete(name)) open.add(name);
    keep();
    show();
  });
  document.addEventListener('htmx:afterSwap', show);
  window.addEventListener('pageshow', show); // (Back brings the filter's text back)
  show();
})();

// Filters of other lists: <input data-filter="#list"> shows only the rows
// whose data-find has its text. The list, and the box itself, can be drawn
// again meanwhile: the text stays.
(() => {
  const texts = {};
  const show = (box) => {
    const rows = document.querySelectorAll(box.dataset.filter + ' tr[data-find]');
    const text = box.value.trim().toLowerCase();
    let found = 0;
    rows.forEach((r) => {
      const other = !r.dataset.find.toLowerCase().includes(text);
      r.classList.toggle('other', other);
      if (!other) found += 1;
    });
    const tools = box.closest('.vm-tools'), note = tools.querySelector('[data-note]');
    tools.hidden = rows.length < 2 && !text;
    const says = text ? `Showing ${found} of ${rows.length}. ${note.dataset.note}` : '';
    if (note.textContent !== says) note.textContent = says;
  };
  const all = () => document.querySelectorAll('input[data-filter]').forEach((box) => {
    if (box.id in texts && box.value !== texts[box.id]) box.value = texts[box.id];
    show(box);
  });
  document.addEventListener('input', (e) => {
    if (!e.target.matches || !e.target.matches('input[data-filter]')) return;
    texts[e.target.id] = e.target.value;
    show(e.target);
  });
  document.addEventListener('htmx:afterSwap', all);
  window.addEventListener('pageshow', all);
  all();
})();

// <button data-dialog="name"> opens <dialog id="name">; it closes with Escape,
// a button with data-close, or once the answer to its form is shown.
(() => {
  document.addEventListener('click', (e) => {
    const b = e.target.closest && e.target.closest('[data-dialog], [data-close]');
    if (!b) return;
    if (b.dataset.dialog) {
      const d = document.getElementById(b.dataset.dialog);
      if (d) d.showModal();
    } else {
      b.closest('dialog').close();
    }
  });
  document.addEventListener('htmx:afterSwap', (e) => {
    const from = e.detail.requestConfig && e.detail.requestConfig.elt;
    const d = from && from.closest && from.closest('dialog[open]');
    if (d) d.close();
  });
})();

// A list with data-fresh="address" is fetched again when someone comes back
// to the page: what it says may have changed on another one meanwhile. Not
// while a form in it is open, chosen from or being sent.
(() => {
  let last = Date.now();
  const refresh = () => {
    if (document.hidden || Date.now() - last < 1000) return;
    last = Date.now();
    document.querySelectorAll('[data-fresh]').forEach(async (el) => {
      const busy = () => el.querySelector('details[open], .htmx-request') || el.querySelector('input:focus, textarea:focus, select:focus')
        || [...el.querySelectorAll('select')].some((s) => s.selectedIndex > 0);
      if (busy()) return;
      const r = await fetch(el.dataset.fresh, { headers: { 'HX-Request': 'true' } }).catch(() => null);
      if (!r || !r.ok || r.redirected || busy()) return;
      const text = await r.text();
      if (busy()) return;
      // (what was said last stays, unless there is something new)
      const said = [...el.querySelectorAll(':scope > .notice')];
      el.innerHTML = text;
      if (!el.querySelector(':scope > .notice')) el.prepend(...said);
      htmx.process(el);
    });
  };
  window.addEventListener('focus', refresh);
  document.addEventListener('visibilitychange', refresh);
  window.addEventListener('pageshow', (e) => { if (e.persisted) { last = 0; refresh(); } });
})();

// What to test in a test version (Release notes): the ticks are kept in the
// browser, by the version and each step's own words.
(() => {
  const list = document.querySelector('[data-ticks]');
  if (!list) return;
  const boxes = [...list.querySelectorAll('input[type=checkbox]')];
  const words = (b) => b.nextElementSibling.textContent.trim();
  let kept = {};
  try { kept = JSON.parse(localStorage.getItem('ticks')) || {}; } catch { /* none, or not allowed */ }
  // (those of earlier versions go)
  const done = new Set(kept.version === list.dataset.ticks ? kept.done : []);
  const count = () => {
    const left = boxes.filter((b) => !b.checked).length;
    document.getElementById('ticks-left').textContent = left ? `${left} left.` : 'All done.';
  };
  boxes.forEach((b) => {
    if (!b.disabled) b.checked = done.has(words(b));
    b.addEventListener('change', () => {
      done[b.checked ? 'add' : 'delete'](words(b));
      try { localStorage.setItem('ticks', JSON.stringify({ version: list.dataset.ticks, done: [...done] })); } catch { /* not kept */ }
      count();
    });
  });
  count();
})();
