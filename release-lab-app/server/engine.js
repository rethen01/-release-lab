/**
 * Движок выполнения: сценарий → этапы → шаги.
 *
 * Этапы «Установка ОС» и «Установка продукта» идут через адаптер гипервизора,
 * этап «Первоначальная настройка» — через настоящий Chromium на веб-интерфейсе ВМ.
 * После каждого шага состояние выполнения сохраняется и рассылается подписчикам,
 * поэтому интерфейс показывает ход работ вживую.
 */
const store = require('./store');
const hv = require('./hypervisor');
const browser = require('./browser');

const WEB_TYPES = new Set(['fill', 'click', 'check', 'uncheck', 'select', 'press']);
const active = new Map();

const baseUrl = () => process.env.RL_BASE || `http://127.0.0.1:${process.env.PORT || 8020}`;
const productUrl = vmId => `${baseUrl()}/product/${vmId}`;
const now = () => new Date().toISOString();

function targetVm(stand, vmId) {
  if (vmId) return stand.vms.find(v => v.id === vmId) || null;
  return stand.vms.find(v => v.role === 'collector' && !v.config.configured)
    || stand.vms.find(v => v.role === 'collector')
    || stand.vms[0] || null;
}

function persist(runId, patch) { return store.update('runs', runId, patch); }

/** Запуск сценария на стенде. Возвращает документ выполнения сразу, работа идёт фоном. */
function start({ workspaceId, standId, scenarioId, values = {}, vmId = null, trigger = 'ivk' }) {
  const stand = store.get('stands', standId);
  const scenario = store.get('scenarios', scenarioId);
  if (!stand) throw new Error('стенд не найден');
  if (!scenario) throw new Error('сценарий не найден');
  const vm = targetVm(stand, vmId);
  if (!vm) throw new Error('на стенде нет ВМ');

  const run = store.insert('runs', {
    workspaceId: workspaceId || stand.workspaceId, standId, scenarioId,
    scenarioName: scenario.name, standName: stand.name, vmId: vm.id, vmName: vm.name,
    status: 'running', startedAt: now(), finishedAt: null, trigger, values,
    stages: scenario.stages.map(s => ({ id: s.id, name: s.name, type: s.type, status: 'pending', startedAt: null, finishedAt: null, steps: s.steps.map(x => ({ title: x.title, status: 'pending' })) }))
  });

  store.update('stands', standId, { status: 'running' });
  store.log({ level: 'info', source: 'run', workspaceId: run.workspaceId, standId, runId: run.id, text: `Запуск «${scenario.name}» на ${stand.name} · ВМ ${vm.name}` });

  const ctl = { cancelled: false };
  active.set(run.id, ctl);
  execute(run.id, scenario, stand, vm, values, ctl).catch(e => {
    persist(run.id, { status: 'error', finishedAt: now(), error: String(e.message || e) });
    store.log({ level: 'error', source: 'run', standId, runId: run.id, text: 'Выполнение прервано: ' + e.message });
  }).finally(() => active.delete(run.id));

  return store.get('runs', run.id);
}

async function execute(runId, scenario, stand, vm, values, ctl) {
  let failed = false;

  for (let si = 0; si < scenario.stages.length; si++) {
    const stage = scenario.stages[si];
    if (ctl.cancelled) { markRest(runId, si, 'skipped'); break; }

    patchStage(runId, si, { status: 'running', startedAt: now() });
    store.log({ level: 'info', source: 'run', standId: stand.id, runId, text: `Этап «${stage.name}» начат` });

    const isWeb = stage.steps.some(s => WEB_TYPES.has(s.type));
    let stageOk = true;

    if (isWeb) {
      const url = productUrl(vm.id);
      const res = await browser.executeSteps(url, stage.steps, values, (i, r) => {
        patchStep(runId, si, i, r);
        store.log({ level: r.status === 'ok' ? 'info' : 'error', source: 'run', standId: stand.id, runId, text: `${r.title} — ${r.status === 'ok' ? 'ок' : r.error}` });
      });
      res.steps.forEach((r, i) => patchStep(runId, si, i, r));
      stageOk = res.ok;
      if (stageOk) {
        const fresh = store.get('stands', stand.id);
        const target = fresh.vms.find(v => v.id === vm.id);
        if (target) target.config.configured = true;
        store.update('stands', stand.id, { vms: fresh.vms });
      }
    } else {
      for (let i = 0; i < stage.steps.length; i++) {
        if (ctl.cancelled) { patchStep(runId, si, i, { status: 'skipped' }); stageOk = false; break; }
        patchStep(runId, si, i, { status: 'running' });
        const r = await hv.perform(stage.steps[i].title, { vmName: vm.name, stand });
        patchStep(runId, si, i, { title: stage.steps[i].title, status: r.ok ? 'ok' : 'error', ms: r.ms, output: r.output });
        store.log({ level: 'info', source: 'stand', standId: stand.id, runId, text: `${stage.steps[i].title} — ок (${r.ms} мс)` });
        if (!r.ok) { stageOk = false; break; }
      }
    }

    patchStage(runId, si, { status: stageOk ? 'ok' : 'error', finishedAt: now() });
    if (!stageOk) {
      failed = true;
      markRest(runId, si + 1, 'skipped');
      store.log({ level: 'error', source: 'run', standId: stand.id, runId, text: `Этап «${stage.name}» завершён с ошибкой` });
      break;
    }
  }

  const status = ctl.cancelled ? 'cancelled' : failed ? 'error' : 'ok';
  persist(runId, { status, finishedAt: now() });
  store.update('stands', stand.id, { status: failed ? 'error' : 'ready' });
  store.log({
    level: failed ? 'error' : 'info', source: 'run', standId: stand.id, runId,
    text: status === 'ok' ? 'Выполнение завершено успешно' : status === 'cancelled' ? 'Выполнение отменено' : 'Выполнение завершено с ошибкой'
  });
}

function patchStage(runId, si, patch) {
  store.update('runs', runId, run => {
    run.stages[si] = { ...run.stages[si], ...patch };
    return run;
  });
}
function patchStep(runId, si, i, patch) {
  store.update('runs', runId, run => {
    const st = run.stages[si];
    st.steps[i] = { ...st.steps[i], ...patch };
    return run;
  });
}
function markRest(runId, fromStage, status) {
  store.update('runs', runId, run => {
    for (let s = fromStage; s < run.stages.length; s++) {
      run.stages[s].status = status;
      run.stages[s].steps = run.stages[s].steps.map(x => ({ ...x, status }));
    }
    return run;
  });
}

function cancel(runId) {
  const ctl = active.get(runId);
  if (!ctl) return false;
  ctl.cancelled = true;
  store.log({ level: 'warn', source: 'run', runId, text: 'Получена команда отмены' });
  return true;
}

module.exports = { start, cancel, productUrl, baseUrl, running: () => [...active.keys()] };
