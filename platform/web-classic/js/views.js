/* Разделы интерфейса. Каждый раздел: html(state) → разметка, mount(root) → обработчики. */
(function () {
  const { el, esc, pill, fmtTime, fmtDate, fmtDur, fmtMs, api, toast, modal, go, views } = RL;
  const bind = (root, sel, fn) => root.querySelectorAll(sel).forEach(n => n.addEventListener('click', e => fn(e, n)));
  const head = (crumbs, title, actions = '') => `
    <div class="top">
      <div><div class="crumbs">${crumbs}</div><h1>${esc(title)}</h1></div>
      <div class="spacer"></div><div class="row-actions">${actions}</div>
    </div>`;
  // Имена стенда и ВМ берём из актуальных данных: в истории они могли не сохраниться.
  const sName = r => r.standName || (RL.standById(r.standId) || {}).name || '—';
  const vName = r => r.vmName || (((RL.standById(r.standId) || {}).vms || []).find(v => v.id === r.vmId) || {}).name || '';
  const stageIcon = s => ({ ok: '✓', error: '✕', running: '●', pending: '○', skipped: '–', cancelled: '–' }[s] || '○');

  // ── общий запуск сценария ──────────────────────────────────────────────────
  function runDialog({ standId, scenarioId, vmId } = {}) {
    const stands = RL.stands();
    const scenarios = RL.scenarios();
    if (!stands.length) return toast('Сначала создайте стенд', 'err');
    if (!scenarios.length) return toast('Сначала запишите сценарий', 'err');
    const sId = standId || stands[0].id;
    const scId = scenarioId || scenarios[0].id;
    const stand = RL.standById(sId);
    const sc = RL.scenarioById(scId);
    const body = `
      <div class="field-row">
        <div class="field"><label>Стенд</label><select id="rStand">${stands.map(s => `<option value="${s.id}" ${s.id === sId ? 'selected' : ''}>${esc(s.name)}</option>`).join('')}</select></div>
        <div class="field"><label>Сценарий</label><select id="rSc">${scenarios.map(s => `<option value="${s.id}" ${s.id === scId ? 'selected' : ''}>${esc(s.name)}</option>`).join('')}</select></div>
      </div>
      <div class="field"><label>ВМ для веб-настройки</label><select id="rVm">${stand.vms.map(v => `<option value="${v.id}" ${v.id === vmId ? 'selected' : ''}>${esc(v.name)} · ${esc(v.role === 'mgmt' ? 'сервер управления' : 'коллектор')} · ${esc(v.ip)}</option>`).join('')}</select></div>
      <div id="rParams">${paramFields(sc)}</div>`;
    const root = modal({
      title: 'Запуск сценария', sub: 'Значения подставятся вместо записанных. Секреты в сценарии не хранятся.', body, okText: 'Запустить',
      onOk: async box => {
        const values = {};
        box.querySelectorAll('[data-param]').forEach(i => values[i.dataset.param] = i.value);
        const run = await api.post('runs', { standId: box.querySelector('#rStand').value, scenarioId: box.querySelector('#rSc').value, vmId: box.querySelector('#rVm').value, values });
        toast('Выполнение запущено', 'ok');
        go('run', { id: run.id });
      }
    });
    const sync = () => {
      const s = RL.standById(root.querySelector('#rStand').value);
      root.querySelector('#rVm').innerHTML = s.vms.map(v => `<option value="${v.id}">${esc(v.name)} · ${esc(v.ip)}</option>`).join('');
      root.querySelector('#rParams').innerHTML = paramFields(RL.scenarioById(root.querySelector('#rSc').value));
    };
    root.querySelector('#rStand').addEventListener('change', sync);
    root.querySelector('#rSc').addEventListener('change', () => { root.querySelector('#rParams').innerHTML = paramFields(RL.scenarioById(root.querySelector('#rSc').value)); });
  }
  function paramFields(sc) {
    if (!sc || !sc.params || !sc.params.length) return '<div class="small muted">У сценария нет параметров.</div>';
    return sc.params.map(p => `
      <div class="field"><label>${esc(p.label)} <span class="mono">${esc(p.key)}</span></label>
      <input type="${p.secret ? 'password' : 'text'}" data-param="${esc(p.key)}" value="${esc(p.example || '')}" placeholder="${p.secret ? 'введите значение для этого запуска' : 'значение'}">
      ${p.secret ? '<div class="hint">секрет — не сохраняется в сценарий</div>' : ''}</div>`).join('');
  }

  // ── ОБЗОР ──────────────────────────────────────────────────────────────────
  views.overview = {
    html() {
      const stands = RL.stands(), runs = RL.runs();
      const vms = stands.reduce((n, s) => n + s.vms.length, 0);
      const today = runs.filter(r => (r.startedAt || '').slice(0, 10) === new Date().toISOString().slice(0, 10));
      const errors = runs.filter(r => r.status === 'error');
      const active = runs.filter(r => r.status === 'running');
      const attention = [
        ...errors.slice(0, 4).map(r => ({ kind: 'run', id: r.id, title: `«${r.scenarioName}» на ${sName(r)}`, text: firstError(r) })),
        ...stands.filter(s => s.status === 'error' && !errors.some(r => r.standId === s.id)).map(s => ({ kind: 'stand', id: s.id, title: s.name, text: 'Стенд в состоянии ошибки' }))
      ];
      return head('Обзор', 'Состояние пространства') + `
        <div class="stats">
          <div class="stat"><b>${stands.length}</b><span>стендов</span></div>
          <div class="stat"><b>${vms}</b><span>виртуальных машин</span></div>
          <div class="stat"><b>${today.length}</b><span>выполнений сегодня</span></div>
          <div class="stat ${errors.length ? 'err' : ''}"><b>${errors.length}</b><span>ошибок</span></div>
        </div>
        <div class="grid-2">
          <div class="card">
            <div class="card-head"><h2>Требует внимания</h2><span class="sub">${attention.length ? attention.length + ' записей' : 'всё спокойно'}</span></div>
            ${attention.length ? attention.map(a => `
              <div class="card-body" style="border-bottom:1px solid var(--line);cursor:pointer" data-att="${a.kind}:${a.id}">
                <b style="font-size:13.5px">${esc(a.title)}</b>
                <div class="small" style="color:var(--err);margin-top:4px">${esc(a.text)}</div>
              </div>`).join('') : '<div class="empty">Ошибок нет. Стенды готовы к работе.</div>'}
          </div>
          <div class="card">
            <div class="card-head"><h2>Активные операции</h2></div>
            ${active.length ? active.map(r => `
              <div class="card-body" style="border-bottom:1px solid var(--line);cursor:pointer" data-run="${r.id}">
                <div style="display:flex;gap:10px;align-items:center"><b style="font-size:13.5px;flex:1">${esc(r.scenarioName)}</b>${pill('running')}</div>
                <div class="small muted" style="margin-top:4px">${esc(sName(r))}${vName(r) ? ' · ВМ ' + esc(vName(r)) : ''} · ${fmtDur(r.startedAt)}</div>
                <div class="progress"><i style="width:${runProgress(r)}%"></i></div>
              </div>`).join('') : '<div class="empty">Сейчас ничего не выполняется.</div>'}
          </div>
        </div>
        <div class="card">
          <div class="card-head"><h2>Последние выполнения</h2><div class="spacer"></div><button class="btn sm" data-all-runs>Все выполнения</button></div>
          ${runsTable(runs.slice(0, 6))}
        </div>`;
    },
    mount(root) {
      bind(root, '[data-att]', (e, n) => { const [k, id] = n.dataset.att.split(':'); go(k === 'run' ? 'run' : 'stand', { id }); });
      bind(root, '[data-run]', (e, n) => go('run', { id: n.dataset.run }));
      bind(root, '[data-all-runs]', () => go('runs'));
      mountRunsTable(root);
    }
  };
  function firstError(run) {
    for (const s of run.stages || []) for (const st of s.steps || []) if (st.status === 'error') return `${s.name}: ${st.error || st.title}`;
    return 'Выполнение завершено с ошибкой';
  }
  function runProgress(run) {
    const all = (run.stages || []).flatMap(s => s.steps || []);
    if (!all.length) return 0;
    return Math.round(all.filter(s => ['ok', 'error', 'skipped'].includes(s.status)).length / all.length * 100);
  }

  // ── СТЕНДЫ ─────────────────────────────────────────────────────────────────
  views.stands = {
    html() {
      const stands = RL.stands();
      return head('Стенды · ' + esc(RL.ws().name || ''), 'Стенды', `<button class="btn primary" data-new-stand>+ Создать стенд</button>`) +
        (stands.length ? `<div class="stand-grid">${stands.map(s => `
          <div class="stand-card" data-stand="${s.id}">
            <h3>${esc(s.name)} ${pill(s.status)}</h3>
            <div class="meta">${esc(s.product)} ${esc(s.version)} · ${esc(s.host)} · ${s.vms.length} ВМ</div>
            <div class="vm-strip">${s.vms.map(v => `<span class="vm-chip ${v.status === 'error' ? 'err' : v.status === 'stopped' ? 'off' : ''}"><i></i>${esc(v.name)}</span>`).join('')}</div>
            ${s.note ? `<div class="small muted" style="margin-top:10px">${esc(s.note)}</div>` : ''}
          </div>`).join('')}</div>`
          : '<div class="card"><div class="empty">Стендов пока нет. Создайте первый — ВМ будут подготовлены симулятором гипервизора.</div></div>');
    },
    mount(root) {
      bind(root, '[data-stand]', (e, n) => go('stand', { id: n.dataset.stand }));
      bind(root, '[data-new-stand]', () => {
        modal({
          title: 'Новый стенд', sub: 'В прототипе ВМ создаёт симулятор Proxmox. Состав и связи — как у настоящего контура.',
          body: `<div class="field"><label>Название</label><input id="sName" placeholder="lab-pam-02"></div>
                 <div class="field-row">
                   <div class="field"><label>Количество ВМ</label><select id="sCount"><option>1</option><option selected>3</option><option>2</option><option>4</option></select><div class="hint">При 2+ первая ВМ — сервер управления</div></div>
                   <div class="field"><label>Версия продукта</label><input id="sVer" value="24.4.0"></div>
                 </div>
                 <div class="field"><label>Примечание</label><input id="sNote" placeholder="для проверки сценариев"></div>`,
          okText: 'Создать',
          onOk: async box => {
            const name = box.querySelector('#sName').value.trim();
            if (!name) throw new Error('Укажите название');
            const s = await api.post('stands', { name, workspaceId: RL.state.wsId, vmCount: Number(box.querySelector('#sCount').value), version: box.querySelector('#sVer').value, note: box.querySelector('#sNote').value });
            await RL.refresh(false); toast('Стенд создан', 'ok'); go('stand', { id: s.id });
          }
        });
      });
    }
  };

  views.stand = {
    html(state) {
      const s = RL.standById(state.params.id);
      if (!s) return '<div class="empty">Стенд не найден</div>';
      const runs = RL.runs().filter(r => r.standId === s.id);
      const current = runs.find(r => r.status === 'running') || runs[0];
      return head(`<a data-back>Стенды</a> <span>/</span> ${esc(s.name)}`, s.name,
        `${pill(s.status)}<button class="btn" data-record>● Записать настройку</button><button class="btn primary" data-run>Запустить сценарий</button><button class="btn danger sm" data-del>Удалить</button>`) + `
        <div class="card">
          <div class="card-head"><h2>Состав стенда</h2><span class="sub">${esc(s.product)} ${esc(s.version)} · ISO ${esc(s.iso)} · ${esc(s.host)}</span></div>
          <div class="card-body"><div class="grid-3">${s.vms.map(v => vmCard(s, v)).join('')}</div>
          ${s.links.length ? `<div style="margin-top:16px"><div class="nav-group" style="padding:0;margin-bottom:8px">Связи между компонентами</div><div class="links">${s.links.map(l => {
            const a = s.vms.find(v => v.id === l.from), b = s.vms.find(v => v.id === l.to);
            return `<div class="link-row"><span class="mono">${esc(a ? a.name : '?')}</span><span class="arrow">→</span><span class="mono">${esc(b ? b.name : '?')}</span><span class="small muted">${esc(l.label)}</span></div>`;
          }).join('')}</div></div>` : ''}
          </div>
        </div>
        <div class="card">
          <div class="card-head"><h2>${current && current.status === 'running' ? 'Текущая операция' : 'Последняя операция'}</h2>${current ? pill(current.status) : ''}</div>
          ${current ? `<div class="card-body">
            <div style="display:flex;gap:10px;align-items:center;margin-bottom:6px"><b>${esc(current.scenarioName)}</b><span class="small muted">${vName(current) ? 'ВМ ' + esc(vName(current)) + ' · ' : ''}${fmtDur(current.startedAt, current.finishedAt)}</span><div class="spacer"></div><button class="btn sm" data-open-run="${current.id}">Подробности</button></div>
            <div class="progress"><i style="width:${runProgress(current)}%"></i></div>
            <div style="margin-top:12px">${(current.stages || []).map(st => `<div class="step-row ${st.status}"><span class="ico">${stageIcon(st.status)}</span><span class="t">${esc(st.name)}</span><span class="ms">${fmtDur(st.startedAt, st.finishedAt)}</span></div>`).join('')}</div>
          </div>` : '<div class="empty">На этом стенде ещё ничего не запускали.</div>'}
        </div>
        <div class="card"><div class="card-head"><h2>История выполнений</h2></div>${runsTable(runs)}</div>`;
    },
    mount(root, state) {
      const s = RL.standById(state.params.id);
      bind(root, '[data-back]', () => go('stands'));
      bind(root, '[data-run]', () => runDialog({ standId: s.id }));
      bind(root, '[data-record]', () => go('recorder', { standId: s.id, vmId: (s.vms.find(v => v.role === 'collector') || s.vms[0]).id }));
      bind(root, '[data-open-run]', (e, n) => go('run', { id: n.dataset.openRun }));
      bind(root, '[data-vm-web]', (e, n) => go('recorder', { standId: s.id, vmId: n.dataset.vmWeb }));
      bind(root, '[data-vm-run]', (e, n) => runDialog({ standId: s.id, vmId: n.dataset.vmRun }));
      bind(root, '[data-power]', async (e, n) => {
        const [vmId, action] = n.dataset.power.split(':');
        await api.post(`stands/${s.id}/vms/${vmId}/power`, { action });
        await RL.refresh(); toast(action === 'stop' ? 'ВМ остановлена' : 'ВМ запущена', 'ok');
      });
      bind(root, '[data-del]', () => modal({
        title: 'Удалить стенд?', sub: 'ВМ и связи будут удалены. История выполнений останется.', okText: 'Удалить',
        onOk: async () => { await api.del('stands/' + s.id); await RL.refresh(false); toast('Стенд удалён'); go('stands'); }
      }));
      mountRunsTable(root);
    }
  };
  function vmCard(s, v) {
    const c = v.config || {};
    return `<div class="vm-card">
      <h4>${esc(v.name)} <span class="role">${v.role === 'mgmt' ? 'сервер управления' : 'коллектор'}</span></h4>
      <div>${pill(v.status === 'running' ? 'ok' : v.status === 'error' ? 'error' : v.status, v.status === 'running' ? 'запущена' : v.status === 'error' ? 'ошибка' : v.status === 'stopped' ? 'остановлена' : 'создана')}</div>
      <dl>
        <dt>Адрес</dt><dd>${esc(v.ip)}</dd>
        <dt>ОС</dt><dd>${esc(v.os)}</dd>
        <dt>Ресурсы</dt><dd>${v.cpu} vCPU / ${v_ram(v)} ГБ / ${v.disk} ГБ</dd>
        <dt>Продукт</dt><dd>${esc(v.product)} ${esc(v.version)}</dd>
        <dt>Настроен</dt><dd>${c.configured ? 'да' : 'нет'}</dd>
        ${c.configured ? `<dt>Домен</dt><dd>${esc(c.domain || '—')}</dd><dt>Управление</dt><dd>${esc(c.managementServer || '—')}</dd>` : ''}
      </dl>
      <div class="vm-actions">
        <button class="btn sm" data-vm-web="${v.id}">Веб-интерфейс</button>
        <button class="btn sm" data-vm-run="${v.id}">Запустить сценарий</button>
        <button class="btn sm" data-power="${v.id}:${v.status === 'stopped' ? 'start' : 'stop'}">${v.status === 'stopped' ? 'Включить' : 'Выключить'}</button>
      </div>
    </div>`;
  }
  const v_ram = v => Math.round(v.ram / 1024);

  // ── СЦЕНАРИИ ───────────────────────────────────────────────────────────────
  views.scenarios = {
    html() {
      const list = RL.scenarios();
      return head('Сценарии · ' + esc(RL.ws().name || ''), 'Сценарии',
        `<button class="btn primary" data-new-sc>● Записать сценарий</button>`) + `
        <div class="card">
          ${list.length ? `<table><thead><tr><th>Сценарий</th><th>Этапы</th><th>Параметров</th><th>Обновлён</th><th></th></tr></thead><tbody>
            ${list.map(s => `<tr class="click" data-sc="${s.id}">
              <td><b>${esc(s.name)}</b><div class="small muted">${esc(s.description || '')}</div></td>
              <td class="mono">${s.stages.map(x => esc(x.name)).join(' → ')}</td>
              <td class="mono">${(s.params || []).length}</td>
              <td class="mono">${fmtDate(s.updatedAt || s.createdAt)}</td>
              <td><button class="btn sm primary" data-sc-run="${s.id}">Запустить</button></td>
            </tr>`).join('')}</tbody></table>`
            : '<div class="empty">Сценариев пока нет. Откройте стенд и запишите настройку — действия станут сценарием.</div>'}
        </div>`;
    },
    mount(root) {
      bind(root, '[data-sc]', (e, n) => { if (e.target.closest('[data-sc-run]')) return; go('scenario', { id: n.dataset.sc }); });
      bind(root, '[data-sc-run]', (e, n) => { e.stopPropagation(); runDialog({ scenarioId: n.dataset.scRun }); });
      bind(root, '[data-new-sc]', () => {
        const stands = RL.stands();
        if (!stands.length) return toast('Сначала создайте стенд', 'err');
        go('recorder', { standId: stands[0].id, vmId: stands[0].vms[0].id });
      });
    }
  };

  views.scenario = {
    html(state) {
      const sc = RL.scenarioById(state.params.id);
      if (!sc) return '<div class="empty">Сценарий не найден</div>';
      return head(`<a data-back>Сценарии</a> <span>/</span> ${esc(sc.name)}`, sc.name,
        `<button class="btn" data-edit>Дозаписать шаги</button><button class="btn primary" data-run>Запустить</button><button class="btn danger sm" data-del>Удалить</button>`) + `
        <div class="card"><div class="card-head"><h2>Этапы</h2><span class="sub">${esc(sc.description || '')}</span></div>
          <div class="card-body">${sc.stages.map((st, i) => `
            <div class="stage">
              <div class="stage-head"><span class="num">${String(i + 1).padStart(2, '0')}</span><b>${esc(st.name)}</b><span class="tag">${esc(st.type)}</span><span class="dur">${st.steps.length} шагов</span></div>
              <div class="stage-body">${st.steps.map(s => `<div class="step-row"><span class="ico">•</span><span class="t">${esc(s.title)}</span><span class="ms">${s.param ? 'параметр: ' + esc(s.param) : s.type === 'hv' ? 'гипервизор' : esc(String(s.value ?? ''))}</span></div>`).join('')}</div>
            </div>`).join('')}</div>
        </div>
        <div class="card"><div class="card-head"><h2>Параметры</h2><span class="sub">подставляются при запуске</span></div>
          ${(sc.params || []).length ? `<table><thead><tr><th>Ключ</th><th>Название</th><th>Пример</th><th>Тип</th></tr></thead><tbody>
            ${sc.params.map(p => `<tr><td class="mono">${esc(p.key)}</td><td>${esc(p.label)}</td><td class="mono">${p.secret ? '••••••' : esc(p.example || '—')}</td><td>${p.secret ? '<span class="tag">секрет</span>' : 'обычный'}</td></tr>`).join('')}
          </tbody></table>` : '<div class="empty">Параметров нет — сценарий выполнится как записан.</div>'}
        </div>`;
    },
    mount(root, state) {
      const sc = RL.scenarioById(state.params.id);
      bind(root, '[data-back]', () => go('scenarios'));
      bind(root, '[data-run]', () => runDialog({ scenarioId: sc.id }));
      bind(root, '[data-edit]', () => {
        const stands = RL.stands();
        if (!stands.length) return toast('Нужен стенд с ВМ', 'err');
        go('recorder', { standId: stands[0].id, vmId: stands[0].vms[0].id, scenarioId: sc.id });
      });
      bind(root, '[data-del]', () => modal({
        title: 'Удалить сценарий?', sub: 'История выполнений сохранится.', okText: 'Удалить',
        onOk: async () => { await api.del('scenarios/' + sc.id); await RL.refresh(false); toast('Сценарий удалён'); go('scenarios'); }
      }));
    }
  };

  // ── ВЫПОЛНЕНИЯ ─────────────────────────────────────────────────────────────
  function runsTable(runs) {
    if (!runs.length) return '<div class="empty">Выполнений ещё не было.</div>';
    return `<table><thead><tr><th>Статус</th><th>Сценарий</th><th>Стенд / ВМ</th><th>Начато</th><th>Длительность</th><th>Кто</th></tr></thead><tbody>
      ${runs.map(r => `<tr class="click" data-run-row="${r.id}">
        <td>${pill(r.status)}</td>
        <td><b>${esc(r.scenarioName)}</b></td>
        <td class="mono">${esc(sName(r))}${vName(r) ? ' · ' + esc(vName(r)) : ''}</td>
        <td class="mono">${fmtDate(r.startedAt)}</td>
        <td class="mono">${fmtDur(r.startedAt, r.finishedAt)}</td>
        <td class="mono">${esc(r.trigger || '')}</td>
      </tr>`).join('')}</tbody></table>`;
  }
  const mountRunsTable = root => bind(root, '[data-run-row]', (e, n) => go('run', { id: n.dataset.runRow }));

  views.runs = {
    html() {
      return head('Выполнения · ' + esc(RL.ws().name || ''), 'Выполнения', `<button class="btn primary" data-run>Запустить сценарий</button>`) +
        `<div class="card">${runsTable(RL.runs())}</div>`;
    },
    mount(root) { mountRunsTable(root); bind(root, '[data-run]', () => runDialog()); }
  };

  views.run = {
    html(state) {
      const r = RL.runById(state.params.id);
      if (!r) return '<div class="empty">Выполнение не найдено</div>';
      const values = Object.entries(r.values || {});
      return head(`<a data-back>Выполнения</a> <span>/</span> ${esc(r.scenarioName)}`, r.scenarioName,
        `${pill(r.status)}${r.status === 'running' ? '<button class="btn danger sm" data-cancel>Отменить</button>' : '<button class="btn sm" data-again>Повторить</button>'}`) + `
        <div class="card"><div class="card-body" style="display:flex;gap:22px;flex-wrap:wrap">
          <div><div class="small muted">Стенд</div><b>${esc(sName(r))}</b></div>
          <div><div class="small muted">ВМ</div><b>${esc(vName(r) || '—')}</b></div>
          <div><div class="small muted">Начато</div><b>${fmtDate(r.startedAt)}</b></div>
          <div><div class="small muted">Длительность</div><b>${fmtDur(r.startedAt, r.finishedAt)}</b></div>
          <div><div class="small muted">Запустил</div><b>${esc(r.trigger || '—')}</b></div>
          <div style="flex:1;min-width:200px"><div class="small muted">Готовность</div><div class="progress"><i style="width:${runProgress(r)}%"></i></div></div>
        </div></div>
        <div class="card"><div class="card-head"><h2>Этапы и шаги</h2><span class="sub">нажмите на шаг, чтобы увидеть вывод</span></div>
          <div class="card-body">${(r.stages || []).map((st, si) => `
            <div class="stage">
              <div class="stage-head"><span class="num">${String(si + 1).padStart(2, '0')}</span><b>${esc(st.name)}</b>${pill(st.status)}<span class="dur">${fmtDur(st.startedAt, st.finishedAt)}</span></div>
              <div class="stage-body">${(st.steps || []).map((s, i) => `
                <div class="step-row ${s.status}" data-step="${si}:${i}" style="cursor:${s.output || s.error ? 'pointer' : 'default'}">
                  <span class="ico">${stageIcon(s.status)}</span>
                  <span class="t">${esc(s.title)}</span>
                  ${s.error ? `<span class="small" style="color:var(--err)">${esc(s.error.slice(0, 60))}</span>` : ''}
                  <span class="ms">${fmtMs(s.ms)}</span>
                </div>
                <div class="step-out hidden" data-out="${si}:${i}" style="display:none">${esc(s.output || s.error || '')}</div>`).join('')}
              </div>
            </div>`).join('')}</div>
        </div>
        ${values.length ? `<div class="card"><div class="card-head"><h2>Значения параметров</h2></div>
          <table><tbody>${values.map(([k, v]) => `<tr><td class="mono">${esc(k)}</td><td class="mono">${esc(/password|secret/i.test(k) ? '••••••' : v)}</td></tr>`).join('')}</tbody></table></div>` : ''}`;
    },
    mount(root, state) {
      const r = RL.runById(state.params.id);
      bind(root, '[data-back]', () => go('runs'));
      bind(root, '[data-step]', (e, n) => {
        const out = root.querySelector(`[data-out="${n.dataset.step}"]`);
        if (out && out.textContent.trim()) out.style.display = out.style.display === 'none' ? 'block' : 'none';
      });
      bind(root, '[data-cancel]', async () => { await api.post(`runs/${r.id}/cancel`); toast('Отмена отправлена'); });
      bind(root, '[data-again]', () => runDialog({ standId: r.standId, scenarioId: r.scenarioId, vmId: r.vmId }));
    }
  };

  // ── ЛОГИ ───────────────────────────────────────────────────────────────────
  views.logs = {
    html() {
      const logs = RL.state.data.logs.filter(l => !l.workspaceId || l.workspaceId === RL.state.wsId);
      return head('Логи', 'Журнал платформы и стендов', `<div class="filters">
        <select id="fSrc"><option value="">все источники</option><option value="run">выполнения</option><option value="stand">стенды</option><option value="platform">платформа</option></select>
        <select id="fLvl"><option value="">любой уровень</option><option value="error">ошибки</option><option value="warn">предупреждения</option><option value="info">информация</option></select>
      </div>`) + `<div class="card"><div class="log" id="logBox">${logs.map(logLine).join('') || '<div class="empty">Записей нет</div>'}</div></div>`;
    },
    mount(root) {
      const apply = () => {
        const src = root.querySelector('#fSrc').value, lvl = root.querySelector('#fLvl').value;
        const logs = RL.state.data.logs.filter(l => (!l.workspaceId || l.workspaceId === RL.state.wsId) && (!src || l.source === src) && (!lvl || l.level === lvl));
        root.querySelector('#logBox').innerHTML = logs.map(logLine).join('') || '<div class="empty">Ничего не найдено</div>';
      };
      root.querySelector('#fSrc').addEventListener('change', apply);
      root.querySelector('#fLvl').addEventListener('change', apply);
    },
    append(entry) {
      const box = document.querySelector('#logBox');
      if (!box) return;
      const tmp = document.createElement('div');
      tmp.innerHTML = logLine(entry);
      box.prepend(tmp.firstChild);
      while (box.children.length > 300) box.lastChild.remove();
    }
  };
  function logLine(l) {
    return `<div class="line ${esc(l.level)}"><span class="t">${fmtTime(l.ts)}</span><span class="src">${esc(l.source)}</span><span class="msg">${esc(l.text)}</span></div>`;
  }

  // ── ИНТЕГРАЦИИ ─────────────────────────────────────────────────────────────
  views.integrations = {
    html() {
      const list = RL.integrations();
      return head('Интеграции', 'Внешние системы') + `
        <div class="banner">Прототип работает в режиме симуляции: обращения к Proxmox и Grafana имитируются, реальные ВМ не создаются. Интерфейс адаптера совпадает с боевым — подключение заменяется без изменения движка.</div>
        <div class="grid-2">${list.map(i => `
          <div class="card" data-int="${i.id}">
            <div class="card-head"><h2>${esc(i.name)}</h2><div class="spacer"></div>${pill(i.status)}</div>
            <div class="card-body">
              <div class="field"><label>${i.kind === 'proxmox' ? 'Адрес API гипервизора' : 'Адрес дашборда'}</label><input value="${esc(i.url)}" data-url placeholder="https://..."></div>
              ${i.kind === 'proxmox' ? `<div class="field"><label>Узел</label><input value="${esc(i.node || '')}" data-node></div>` : ''}
              ${i.note ? `<div class="small muted" style="margin-bottom:12px">${esc(i.note)}</div>` : ''}
              <div class="row-actions"><button class="btn sm" data-save>Сохранить</button><button class="btn sm primary" data-test>Проверить соединение</button></div>
            </div>
          </div>`).join('')}</div>`;
    },
    mount(root) {
      root.querySelectorAll('[data-int]').forEach(card => {
        const id = card.dataset.int;
        card.querySelector('[data-save]').addEventListener('click', async () => {
          const patch = { url: card.querySelector('[data-url]').value };
          const node = card.querySelector('[data-node]');
          if (node) patch.node = node.value;
          await api.patch('integrations/' + id, patch);
          await RL.refresh(false); toast('Настройки сохранены', 'ok'); RL.render();
        });
        card.querySelector('[data-test]').addEventListener('click', async () => {
          const r = await api.post('integrations/' + id + '/test');
          await RL.refresh(false);
          toast(r.ok ? 'Соединение установлено (симуляция)' : 'Адрес не задан', r.ok ? 'ok' : 'err');
          RL.render();
        });
      });
    }
  };

  // ── НАСТРОЙКИ ПРОСТРАНСТВА ─────────────────────────────────────────────────
  views.settings = {
    html() {
      const w = RL.ws();
      return head('Настройки', 'Пространство «' + (w.name || '') + '»') + `
        <div class="grid-2">
          <div class="card">
            <div class="card-head"><h2>Основное</h2></div>
            <div class="card-body">
              <div class="field"><label>Название</label><input id="wName" value="${esc(w.name || '')}"></div>
              <div class="field"><label>Проверяемый релиз</label><input id="wRel" value="${esc(w.release || '')}" placeholder="24.4.0"></div>
              <div class="field"><label>Тип пространства</label><select id="wKind"><option value="lab" ${w.kind === 'lab' ? 'selected' : ''}>Лаборатория — личное</option><option value="acceptance" ${w.kind === 'acceptance' ? 'selected' : ''}>Приёмка — совместное</option></select></div>
              <button class="btn primary" id="wSave">Сохранить</button>
            </div>
          </div>
          <div class="card">
            <div class="card-head"><h2>Участники</h2><span class="sub">${w.shared ? 'доступ открыт коллегам' : 'только владелец'}</span></div>
            <table><thead><tr><th>Участник</th><th>Права</th><th></th></tr></thead><tbody>
              ${(w.members || []).map((m, i) => `<tr><td><b>${esc(m.name)}</b></td>
                <td><select data-role="${i}" ${m.role === 'owner' ? 'disabled' : ''}>
                  <option value="owner" ${m.role === 'owner' ? 'selected' : ''}>владелец</option>
                  <option value="editor" ${m.role === 'editor' ? 'selected' : ''}>может управлять</option>
                  <option value="viewer" ${m.role === 'viewer' ? 'selected' : ''}>только просмотр</option>
                </select></td>
                <td>${m.role === 'owner' ? '' : `<button class="btn sm danger" data-rm="${i}">Убрать</button>`}</td></tr>`).join('')}
            </tbody></table>
            <div class="card-body" style="display:flex;gap:8px"><input id="mName" placeholder="логин коллеги" style="flex:1;height:34px;border-radius:8px;border:1px solid var(--line);background:var(--panel-2);color:var(--text);padding:0 11px;outline:none"><button class="btn" id="mAdd">Добавить</button></div>
          </div>
        </div>
        <div class="card"><div class="card-head"><h2>Ссылка для коллег</h2></div><div class="card-body">
          <div class="mono">${esc(location.origin + location.pathname)}?workspace=${esc(w.id || '')}</div>
          <div class="small muted" style="margin-top:8px">Ссылка не предоставляет доступ сама по себе: необходим вход и членство в пространстве.</div>
        </div></div>`;
    },
    mount(root) {
      const w = RL.ws();
      const actor = RL.state.user || {};
      const canManageMembers = (w.members || []).some(m => m.name === actor.name && m.role === 'owner');
      if (!canManageMembers) {
        root.querySelectorAll('[data-role], [data-rm], #mName, #mAdd').forEach(el => { el.disabled = true; });
      }
      root.querySelector('#wSave').addEventListener('click', async () => {
        const kind = root.querySelector('#wKind').value;
        await api.patch('workspaces/' + w.id, { name: root.querySelector('#wName').value, release: root.querySelector('#wRel').value, kind, shared: kind === 'acceptance' });
        await RL.refresh(false); toast('Сохранено', 'ok'); RL.render();
      });
      root.querySelectorAll('[data-role]').forEach(sel => sel.addEventListener('change', async () => {
        const members = [...w.members]; members[Number(sel.dataset.role)].role = sel.value;
        await api.patch('workspaces/' + w.id, { members }); await RL.refresh(false); toast('Права обновлены', 'ok');
      }));
      bind(root, '[data-rm]', async (e, n) => {
        const members = w.members.filter((_, i) => i !== Number(n.dataset.rm));
        await api.patch('workspaces/' + w.id, { members }); await RL.refresh(false); RL.render();
      });
      root.querySelector('#mAdd').addEventListener('click', async () => {
        const name = root.querySelector('#mName').value.trim();
        if (!name) return;
        await api.patch('workspaces/' + w.id, { members: [...(w.members || []), { name, role: 'editor' }] });
        await RL.refresh(false); toast('Участник добавлен', 'ok'); RL.render();
      });
    }
  };
})();
