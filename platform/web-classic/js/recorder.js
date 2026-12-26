/* Раздел записи веб-настройки: настоящий Chromium на ВМ стенда.
   Транспорт: WebSocket /recorder/ws, при недоступности — SSE + POST пачками. */
(function () {
  const { el, esc, api, toast, modal, go, views, pill } = RL;
  let S = null;   // активная сессия

  const paramKey = a => {
    const l = a.locator;
    if (l.strategy === 'testid') return l.value.replace(/-/g, '_');
    if (l.strategy === 'css' && String(l.value).startsWith('#')) return l.value.slice(1).replace(/-/g, '_');
    return 'param_' + (a.id || '');
  };

  views.recorder = {
    html(state) {
      const stand = RL.standById(state.params.standId);
      const vm = stand && stand.vms.find(v => v.id === state.params.vmId);
      const sc = state.params.scenarioId ? RL.scenarioById(state.params.scenarioId) : null;
      if (!stand || !vm) return '<div class="empty">Стенд или ВМ не найдены</div>';
      return `
        <div class="top">
          <div><div class="crumbs"><a data-back>Стенды</a> <span>/</span> <a data-stand>${esc(stand.name)}</a> <span>/</span> ${esc(vm.name)}</div>
          <h1>Запись веб-настройки</h1></div>
          <div class="spacer"></div>
          <div class="row-actions">
            <span class="pill" id="recPill">запись выключена</span>
            <button class="btn primary" id="recBtn">● Начать запись</button>
            <button class="btn" id="stopBtn" disabled>■ Завершить</button>
          </div>
        </div>
        <div class="card"><div class="recorder">
          <div class="browser">
            <div class="urlbar">
              <input id="url" spellcheck="false" aria-label="Адрес страницы продукта">
              <button class="btn sm" id="goBtn">Перейти</button>
              <button class="btn sm" id="resetBtn">Сброс</button>
            </div>
            <div class="viewport" id="viewport" tabindex="0">
              <div class="ph" id="ph">Запускаю Chromium и открываю веб-интерфейс ВМ ${esc(vm.name)}…</div>
              <img id="screen" alt="Экран браузера стенда" style="display:none">
            </div>
            <div class="hintbar">Кликни по странице, чтобы отдать ей фокус, и работай как обычно: мышь, клавиатура, колесо. Действия появятся справа.</div>
          </div>
          <div class="steps-pane">
            <div class="steps-head"><b>Записанные действия</b><span class="pill" id="stepCount">0</span><div class="spacer"></div><button class="btn sm" id="checkBtn" disabled>Проверить</button></div>
            <div class="steps-list" id="steps"><div class="empty">Нажми «Начать запись» и пройди настройку продукта.</div></div>
            <div class="savebar">
              <input id="scName" placeholder="Название сценария" value="${esc(sc ? sc.name : 'Первичная настройка ' + vm.name)}">
              <button class="btn primary" id="saveBtn" disabled>Сохранить</button>
            </div>
          </div>
        </div></div>`;
    },

    mount(root, state) {
      const stand = RL.standById(state.params.standId);
      const vm = stand && stand.vms.find(v => v.id === state.params.vmId);
      if (!stand || !vm) return;
      const productUrl = `product/${vm.id}`;
      S = { actions: [], recording: false, stand, vm, scenarioId: state.params.scenarioId || null, transport: null, send: () => {}, close: () => {}, previewResolve: null };

      root.querySelector('[data-back]').addEventListener('click', () => go('stands'));
      root.querySelector('[data-stand]').addEventListener('click', () => go('stand', { id: stand.id }));
      root.querySelector('#url').value = new URL(productUrl, location.href).href;

      const screen = root.querySelector('#screen');
      const vp = root.querySelector('#viewport');
      let vw = 1280, vh = 800;

      // ── отрисовка шагов ──
      function renderSteps(list = S.actions, statuses = null) {
        const box = root.querySelector('#steps');
        box.innerHTML = '';
        root.querySelector('#stepCount').textContent = list.length;
        root.querySelector('#saveBtn').disabled = !!statuses || !list.length || S.recording;
        root.querySelector('#checkBtn').disabled = !!statuses || !list.length || S.recording;
        if (!list.length) { box.appendChild(el('div', { class: 'empty', text: S.recording ? 'Жду первое действие в странице продукта…' : 'Нажми «Начать запись» и пройди настройку продукта.' })); return; }
        list.forEach((a, i) => {
          const card = el('div', { class: 'step-card' });
          const top = el('div', { class: 'top' }, [
            el('span', { class: 'n', text: String(i + 1).padStart(2, '0') }),
            el('span', { class: 'title', text: a.title || a.type }),
            el('span', { class: 'tag ' + a.type, text: a.type })
          ]);
          if (statuses && statuses[i]) top.appendChild(el('span', { class: 'small', style: `color:var(--${statuses[i] === 'ok' ? 'ok' : 'err'})`, text: statuses[i] === 'ok' ? '✓' : '✕' }));
          card.appendChild(top);
          if (a.type === 'fill' || a.type === 'select') {
            card.appendChild(el('div', { class: 'step-val' }, [el('code', { text: a.secret ? '•••••••• (секрет)' : (a.value || '—') })]));
            const cb = el('input', { type: 'checkbox' });
            cb.checked = a.secret || !!a._param; cb.disabled = !!a.secret || !!statuses;
            const name = el('input', { type: 'text', value: a._param || paramKey(a) });
            name.disabled = !cb.checked || !!statuses;
            cb.addEventListener('change', () => { a._param = cb.checked ? name.value : null; name.disabled = !cb.checked; });
            name.addEventListener('input', () => { if (cb.checked) a._param = name.value.trim(); });
            card.appendChild(el('div', { class: 'step-param' }, [cb, el('span', { text: 'параметр' }), name]));
          }
          const lv = typeof a.locator.value === 'object' ? `${a.locator.strategy}: ${a.locator.value.role} «${a.locator.value.name}»` : `${a.locator.strategy}: ${a.locator.value}`;
          card.appendChild(el('div', { class: 'loc', text: lv }));
          box.appendChild(card);
        });
      }
      function onAction(a) {
        a.id = 'a' + (S.actions.length + 1);
        const last = S.actions[S.actions.length - 1];
        if (a.type === 'fill' && last && last.type === 'fill' && JSON.stringify(last.locator) === JSON.stringify(a.locator)) { last.value = a.value; renderSteps(); return; }
        if (a.secret) a._param = paramKey(a);
        S.actions.push(a); renderSteps();
      }
      function setRec(on) {
        S.recording = on;
        root.querySelector('#recBtn').disabled = on;
        root.querySelector('#stopBtn').disabled = !on;
        const p = root.querySelector('#recPill');
        p.className = 'pill' + (on ? ' rec' : '');
        p.textContent = on ? 'идёт запись' : 'запись выключена';
        renderSteps();
      }

      // ── сообщение от браузера ──
      function onMsg(m) {
        switch (m.t) {
          case 'hello': S.transport = m.transport; connectOpen(); break;
          case 'ready':
            // Экран показываем только с первым кадром — иначе мелькает пустая картинка.
            root.querySelector('#ph').textContent = 'Страница открыта, жду первый кадр…';
            root.querySelector('#url').value = m.url;
            break;
          case 'frame':
            vw = m.w || vw; vh = m.h || vh;
            screen.src = 'data:image/jpeg;base64,' + m.data;
            if (screen.style.display !== 'block') { screen.style.display = 'block'; root.querySelector('#ph').style.display = 'none'; }
            break;
          case 'url': root.querySelector('#url').value = m.url; break;
          case 'action': onAction(m.action); break;
          case 'action-update': if (S.actions[m.index]) { S.actions[m.index].value = m.action.value; renderSteps(); } break;
          case 'preview-done': if (S.previewResolve) { S.previewResolve(m); S.previewResolve = null; } break;
          case 'error': toast(m.message, 'err'); break;
        }
      }
      function connectOpen() { S.send({ t: 'open', url: new URL(productUrl, location.href).href }); }

      // ── транспорт ──
      function connectWS() {
        const base = location.pathname.replace(/[^/]*$/, '');
        let ws;
        try { ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + base + 'recorder/ws'); }
        catch (e) { return connectSSE(); }
        const timer = setTimeout(() => { try { ws.close(); } catch {} connectSSE(); }, 4000);
        ws.onmessage = ev => onMsg(JSON.parse(ev.data));
        ws.onopen = () => { clearTimeout(timer); S.send = o => { if (ws.readyState === 1) ws.send(JSON.stringify(o)); }; };
        ws.onerror = () => { clearTimeout(timer); connectSSE(); };
        S.close = () => { try { ws.close(); } catch {} };
      }
      function connectSSE() {
        if (S.transport === 'sse') return;
        const sid = 's' + Math.random().toString(36).slice(2, 10);
        const es = new EventSource('recorder/sse?sid=' + sid);
        let chain = Promise.resolve(), queue = [], timer = null;
        const raw = o => { chain = chain.then(() => fetch('recorder/rpc?sid=' + sid, { method: 'POST', headers: { 'content-type': 'application/json', 'x-csrf-token': RL.state.csrf || '' }, body: JSON.stringify(o) })).catch(() => {}); return chain; };
        const flush = () => { if (timer) { clearTimeout(timer); timer = null; } if (queue.length) { const items = queue; queue = []; raw({ t: 'batch', items }); } };
        S.send = o => {
          if (['key', 'mouse', 'insert'].includes(o.t)) { queue.push(o); if (!timer) timer = setTimeout(flush, 25); return; }
          flush(); return raw(o);
        };
        es.onmessage = ev => onMsg(JSON.parse(ev.data));
        es.onerror = () => { root.querySelector('#ph').textContent = 'Нет связи с браузером стенда. Обнови страницу.'; };
        S.close = () => { try { es.close(); } catch {} };
      }
      connectWS();

      // ── ввод пользователя ──
      const coords = e => { const r = screen.getBoundingClientRect(); return { x: Math.round((e.clientX - r.left) / r.width * vw), y: Math.round((e.clientY - r.top) / r.height * vh) }; };
      screen.addEventListener('mousedown', e => { vp.focus(); S.send({ t: 'mouse', kind: 'mousePressed', ...coords(e), clickCount: e.detail || 1 }); e.preventDefault(); });
      screen.addEventListener('mouseup', e => S.send({ t: 'mouse', kind: 'mouseReleased', ...coords(e), clickCount: e.detail || 1 }));
      let lastMove = 0;
      screen.addEventListener('mousemove', e => { const n = Date.now(); if (n - lastMove < 60) return; lastMove = n; S.send({ t: 'mouse', kind: 'mouseMoved', ...coords(e), buttons: e.buttons }); });
      screen.addEventListener('wheel', e => { e.preventDefault(); S.send({ t: 'mouse', kind: 'mouseWheel', ...coords(e), deltaX: e.deltaX, deltaY: e.deltaY }); }, { passive: false });
      screen.addEventListener('contextmenu', e => e.preventDefault());
      vp.addEventListener('keydown', e => {
        if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v') return;
        e.preventDefault();
        // Сочетания с Ctrl/Cmd отдаём браузеру без текста — иначе Ctrl+A вставил бы букву «a».
        const plain = !e.ctrlKey && !e.metaKey;
        const text = plain && e.key.length === 1 ? e.key : (plain && e.key === 'Enter' ? '\r' : undefined);
        S.send({ t: 'key', kind: 'down', key: e.key, code: e.code, keyCode: e.keyCode, text, shift: e.shiftKey, ctrl: e.ctrlKey, alt: e.altKey, meta: e.metaKey });
      });
      vp.addEventListener('keyup', e => { e.preventDefault(); S.send({ t: 'key', kind: 'up', key: e.key, code: e.code, keyCode: e.keyCode }); });
      vp.addEventListener('paste', e => { const t = (e.clipboardData || window.clipboardData).getData('text'); if (t) { e.preventDefault(); S.send({ t: 'insert', text: t }); } });

      // ── кнопки ──
      root.querySelector('#recBtn').addEventListener('click', () => { S.actions = []; S.send({ t: 'rec', on: true }); setRec(true); vp.focus(); });
      root.querySelector('#stopBtn').addEventListener('click', () => { S.send({ t: 'rec', on: false }); setRec(false); toast('Записано шагов: ' + S.actions.length, 'ok'); });
      root.querySelector('#goBtn').addEventListener('click', () => S.send({ t: 'nav', url: root.querySelector('#url').value.trim() }));
      root.querySelector('#url').addEventListener('keydown', e => { if (e.key === 'Enter') S.send({ t: 'nav', url: root.querySelector('#url').value.trim() }); });
      root.querySelector('#resetBtn').addEventListener('click', () => { S.send({ t: 'open', url: new URL(productUrl, location.href).href }); S.actions = []; setRec(false); });

      function collect() {
        const steps = [], params = [];
        S.actions.forEach(a => {
          const s = { type: a.type, locator: a.locator, title: a.title };
          if (a.key) s.key = a.key;
          if (a.type === 'fill' || a.type === 'select') {
            if (a.secret || a._param) {
              const key = (a._param || paramKey(a)).trim();
              s.param = key;
              const existing = params.find(p => p.key === key);
              if (existing) { existing.secret = existing.secret || !!a.secret; if (existing.secret) existing.example = ''; }
              else params.push({ key, label: (a.title || '').replace(/^Заполнить «|»$/g, ''), example: a.secret ? '' : (a.value ?? ''), secret: !!a.secret });
            } else s.value = a.value;
          }
          steps.push(s);
        });
        return { steps, params };
      }

      root.querySelector('#saveBtn').addEventListener('click', async () => {
        const { steps, params } = collect();
        const name = root.querySelector('#scName').value.trim() || 'Сценарий';
        if (S.scenarioId) {
          const sc = RL.scenarioById(S.scenarioId);
          const stages = sc.stages.map(st => st.type === 'config' ? { ...st, steps } : st);
          await api.patch('scenarios/' + sc.id, { stages, params, name });
          toast('Сценарий обновлён', 'ok');
        } else {
          await api.post('scenarios', { name, workspaceId: RL.state.wsId, params, stages: [{ id: 'st_conf', type: 'config', name: 'Первоначальная настройка', steps }] });
          toast('Сценарий сохранён', 'ok');
        }
        await RL.refresh(false);
        go('scenarios');
      });

      // проверка записанного на другой ВМ — до сохранения
      root.querySelector('#checkBtn').addEventListener('click', () => {
        const { steps, params } = collect();
        const others = RL.stands().flatMap(s => s.vms.map(v => ({ ...v, standName: s.name })));
        const body = `
          <div class="field"><label>Проверить на ВМ</label><select id="pVm">${others.map(v => `<option value="${v.id}" ${v.id === vm.id ? '' : ''}>${esc(v.standName)} · ${esc(v.name)}</option>`).join('')}</select></div>
          ${params.map(p => `<div class="field"><label>${esc(p.label)} <span class="mono">${esc(p.key)}</span></label><input type="${p.secret ? 'password' : 'text'}" data-p="${esc(p.key)}" value="${esc(p.secret ? '' : (p.example || ''))}"></div>`).join('')}`;
        modal({
          title: 'Проверка сценария', sub: 'Шаги выполнятся на выбранной ВМ с указанными значениями. Сценарий при этом не сохраняется.', body, okText: 'Выполнить',
          onOk: async box => {
            const values = {};
            box.querySelectorAll('[data-p]').forEach(i => values[i.dataset.p] = i.value);
            const target = box.querySelector('#pVm').value;
            const url = new URL('product/' + target, location.href).href;
            const res = await new Promise(resolve => { S.previewResolve = resolve; S.send({ t: 'preview', url, steps, values }); setTimeout(() => resolve({ ok: false, steps: [], timeout: true }), 60000); });
            const statuses = res.steps.map(s => s.status);
            renderSteps(steps.map((s, i) => ({ ...s, id: 'p' + i })), statuses);
            toast(res.ok ? 'Все шаги выполнены успешно' : 'Проверка остановлена на ошибке', res.ok ? 'ok' : 'err');
            await RL.refresh(false);
          }
        });
      });

      renderSteps();
    },

    leave() { if (S) { try { S.send({ t: 'close' }); } catch {} S.close(); S = null; } },
    onRunChange() { /* executions updates are shown in other views */ }
  };
})();
