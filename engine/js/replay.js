// Инжектируется при воспроизведении: разрешение структурированных локаторов,
// геометрия для настоящих кликов, фокус/выделение и установка значений.
// Стратегии совпадают с рекордером: testid → label → placeholder → role → css.
(() => {
  if (window.__rlReplay) return;
  const norm = s => (s || '').trim().replace(/\s+/g, ' ').toLowerCase();
  const txt = el => (el.innerText || el.value || el.getAttribute('aria-label') || '').trim().replace(/\s+/g, ' ');

  function visible(el) {
    if (!el || !el.getClientRects) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    return el.offsetParent !== null || getComputedStyle(el).position === 'fixed';
  }

  function candidates(loc) {
    if (loc.strategy === 'testid') {
      return Array.from(document.querySelectorAll('[data-testid="' + CSS.escape(loc.value) + '"]'));
    }
    if (loc.strategy === 'id') { const el = document.getElementById(loc.value); return el ? [el] : []; }
    if (loc.strategy === 'name') return Array.from(document.getElementsByName(loc.value));
    if (loc.strategy === 'placeholder') {
      return Array.from(document.querySelectorAll('input[placeholder],textarea[placeholder]'))
        .filter(el => norm(el.placeholder).includes(norm(loc.value)));
    }
    if (loc.strategy === 'label') {
      const want = norm(loc.value);
      const out = [];
      document.querySelectorAll('label').forEach(l => {
        if (!norm(l.innerText).includes(want)) return;
        const forId = l.getAttribute('for');
        if (forId) { const t = document.getElementById(forId); if (t) out.push(t); }
        else { const t = l.querySelector('input,select,textarea'); if (t) out.push(t); }
      });
      document.querySelectorAll('[aria-label]').forEach(el => {
        if (norm(el.getAttribute('aria-label')).includes(want)) out.push(el);
      });
      return out;
    }
    if (loc.strategy === 'role') {
      const role = loc.value.role, name = norm(loc.value.name);
      return Array.from(document.querySelectorAll('button,a,input,[role]')).filter(el => {
        const r = el.getAttribute('role')
          || (el.tagName === 'BUTTON' ? 'button'
            : el.tagName === 'A' ? 'link'
            : el.tagName === 'INPUT' && /^(button|submit)$/i.test(el.type) ? 'button' : '');
        return r === role && norm(txt(el)).includes(name);
      });
    }
    try { return Array.from(document.querySelectorAll(loc.value)); } catch (e) { return []; }
  }

  function find(loc) { return candidates(loc).find(visible) || null; }

  function info(el) {
    const r = el.getBoundingClientRect();
    return {
      found: true,
      x: Math.round(r.left + r.width / 2),
      y: Math.round(r.top + r.height / 2),
      w: Math.round(r.width),
      h: Math.round(r.height),
      tag: el.tagName.toLowerCase(),
      type: (el.type || '').toLowerCase(),
      checked: !!el.checked,
      value: el.value || ''
    };
  }

  window.__rlReplay = {
    resolve(loc) {
      const el = find(loc);
      if (!el) return { found: false };
      // Как Playwright: элемент за пределами viewport прокручиваем в центр.
      const r = el.getBoundingClientRect();
      if (r.bottom > window.innerHeight || r.top < 0 || r.right > window.innerWidth || r.left < 0) {
        el.scrollIntoView({ block: 'center', inline: 'center' });
      }
      return info(el);
    },
    focus(loc) { const el = find(loc); if (!el) return { found: false }; el.focus(); return { found: true }; },
    focusSelect(loc) {
      const el = find(loc); if (!el) return { found: false };
      el.focus();
      if (el.setSelectionRange) { try { el.setSelectionRange(0, (el.value || '').length); } catch (e) {} }
      else if (el.select) { el.select(); }
      return { found: true };
    },
    setValue(loc, value) {
      const el = find(loc); if (!el) return { found: false };
      if (el.tagName === 'SELECT') {
        const opt = Array.from(el.options).find(o => o.value === value);
        if (!opt) return { found: true, error: 'нет опции «' + value + '»' };
      }
      el.value = value;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return { found: true };
    },
    state(loc) {
      const el = find(loc);
      return el ? { found: true, checked: !!el.checked, value: el.value || '' } : { found: false };
    }
  };
})();