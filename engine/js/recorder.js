// Инжектируется в страницу продукта. Пишет СЕМАНТИЧЕСКИЕ действия (fill/click/check/select),
// а не сырые нажатия клавиш. Отправляет их в движок через CDP-биндинг __rlRecord.
// Порт recorder.js прототипа — логика совпадает намеренно (паритет).
(() => {
  if (window.__rlInstalled) return;
  window.__rlInstalled = true;
  let enabled = false;
  window.__rlSetEnabled = v => { enabled = !!v; };
  // В локальном режиме запись ограничена контейнером с страницей продукта
  const inRoot = el => !window.__rlRoot || !!(el && el.closest && el.closest(window.__rlRoot));

  const send = a => { try { window.__rlRecord(JSON.stringify(a)); } catch (e) {} };

  const txt = el => (el.innerText || el.value || el.getAttribute('aria-label') || '').trim().replace(/\s+/g, ' ').slice(0, 60);

  function labelOf(el) {
    if (el.getAttribute('aria-label')) return el.getAttribute('aria-label');
    if (el.id) {
      const l = document.querySelector('label[for="' + CSS.escape(el.id) + '"]');
      if (l) return txt(l);
    }
    const wrap = el.closest('label');
    if (wrap) return txt(wrap);
    return '';
  }

  function cssPath(el) {
    const parts = [];
    let n = el;
    while (n && n.nodeType === 1 && parts.length < 4 && n !== document.body) {
      let p = n.tagName.toLowerCase();
      if (n.id) { parts.unshift('#' + CSS.escape(n.id)); break; }
      const sibs = Array.from(n.parentNode ? n.parentNode.children : []).filter(x => x.tagName === n.tagName);
      if (sibs.length > 1) p += ':nth-of-type(' + (sibs.indexOf(n) + 1) + ')';
      parts.unshift(p);
      n = n.parentNode;
    }
    return parts.join(' > ');
  }

  // Приоритет локаторов: testid → label → id → name → role → placeholder → css
  function locator(el) {
    const tid = el.getAttribute('data-testid');
    if (tid) return { strategy: 'testid', value: tid };
    const lab = labelOf(el);
    if (lab && /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName)) return { strategy: 'label', value: lab };
    if (el.id && !/^[0-9]|:r[0-9]|ember|react/i.test(el.id)) return { strategy: 'css', value: '#' + CSS.escape(el.id) };
    if (el.name) return { strategy: 'css', value: el.tagName.toLowerCase() + '[name="' + CSS.escape(el.name) + '"]' };
    const role = el.getAttribute('role') || (el.tagName === 'BUTTON' ? 'button' : el.tagName === 'A' ? 'link' : '');
    if (role && txt(el)) return { strategy: 'role', value: { role, name: txt(el) } };
    if (el.placeholder) return { strategy: 'placeholder', value: el.placeholder };
    return { strategy: 'css', value: cssPath(el) };
  }

  const isText = el => /^(TEXTAREA)$/.test(el.tagName) ||
    (/^INPUT$/.test(el.tagName) && !/^(checkbox|radio|button|submit|file|range|color)$/i.test(el.type));

  document.addEventListener('click', e => {
    if (!enabled || !inRoot(e.target)) return;
    const el = e.target.closest('button, a, input, select, textarea, label, [role="button"], [role="tab"]') || e.target;
    if (isText(el)) return;                       // клик по текстовому полю не нужен — будет fill
    if (el.tagName === 'SELECT') return;          // выбор фиксируется по change
    if (el.tagName === 'INPUT' && /^(checkbox|radio)$/i.test(el.type)) {
      send({ type: el.checked ? 'check' : 'uncheck', locator: locator(el), title: (el.checked ? 'Отметить' : 'Снять') + ' «' + (labelOf(el) || el.name || 'флажок') + '»' });
      return;
    }
    send({ type: 'click', locator: locator(el), title: 'Нажать «' + (txt(el) || labelOf(el) || el.tagName.toLowerCase()) + '»' });
  }, true);

  document.addEventListener('change', e => {
    if (!enabled || !inRoot(e.target)) return;
    const el = e.target;
    if (el.tagName === 'SELECT') {
      const opt = el.options[el.selectedIndex];
      send({ type: 'select', locator: locator(el), value: el.value, title: 'Выбрать «' + (opt ? opt.text : el.value) + '» в «' + (labelOf(el) || el.name) + '»' });
      return;
    }
    if (isText(el)) {
      const secret = /^password$/i.test(el.type);
      send({
        type: 'fill', locator: locator(el),
        value: secret ? '' : el.value, secret,
        title: 'Заполнить «' + (labelOf(el) || el.name || el.placeholder || 'поле') + '»'
      });
    }
  }, true);

  document.addEventListener('keydown', e => {
    if (!enabled || e.key !== 'Enter' || !inRoot(e.target)) return;
    const el = e.target;
    send({ type: 'press', locator: locator(el), key: 'Enter', title: 'Нажать Enter' });
  }, true);

  // Значения полей на момент старта записи — чтобы propose-параметры знали контекст
  window.__rlSnapshot = () => Array.from(document.querySelectorAll('input,select,textarea')).map(el => ({
    name: el.name || el.id || '', label: labelOf(el), type: el.type || el.tagName.toLowerCase(), value: /^password$/i.test(el.type) ? '' : el.value
  }));
})();