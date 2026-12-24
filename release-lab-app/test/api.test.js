/** Проверка REST API и движка выполнения на отдельном экземпляре приложения. */
const { startServer, ok, api, wait } = require('./harness');

(async () => {
  const srv = await startServer();
  const B = srv.base;
  try {
    console.log('\n1. Начальные данные');
    const boot = await api(B, 'GET', 'bootstrap');
    ok(boot.workspaces.length === 2, 'два пространства: лаборатория и приёмка');
    ok(boot.stands.length === 4, 'четыре демонстрационных стенда');
    ok(boot.stands.some(s => s.vms.length === 3 && s.links.length === 2), 'есть стенд из трёх ВМ со связями');
    ok(boot.runs.some(r => r.status === 'error'), 'в истории есть выполнение с ошибкой');
    ok(boot.scenarios.every(s => s.stages.length > 0), 'у каждого сценария есть этапы');

    console.log('\n2. Создание стенда');
    const lab = boot.workspaces.find(w => w.kind === 'lab');
    const stand = await api(B, 'POST', 'stands', { name: 'test-stand', workspaceId: lab.id, vmCount: 2, note: 'создан тестом' });
    ok(stand.vms.length === 2, 'созданы две ВМ');
    ok(stand.vms[0].role === 'mgmt' && stand.vms[1].role === 'collector', 'роли распределены: сервер управления и коллектор');
    ok(stand.links.length === 1, 'связь коллектора с сервером управления создана');

    console.log('\n3. Сценарий и запуск');
    const sc = boot.scenarios.find(s => s.name === 'Первичная настройка коллектора');
    const vm = stand.vms[1];
    const before = (await api(B, 'GET', `vm/${vm.id}/config`));
    ok(before.configured === false, 'новая ВМ ещё не настроена');
    const run = await api(B, 'POST', 'runs', { standId: stand.id, scenarioId: sc.id, vmId: vm.id, values: { hostname: 'test-collector', domain_controller: '10.99.1.10', management_server: '10.99.1.20', admin_password: 'secret' } });
    ok(run.status === 'running', 'выполнение запущено');
    let final = run;
    for (let i = 0; i < 60; i++) { await wait(500); final = await api(B, 'GET', 'runs/' + run.id); if (final.status !== 'running') break; }
    ok(final.status === 'ok', 'выполнение завершилось успешно: ' + final.status);
    ok(final.stages[0].steps.every(s => s.status === 'ok'), 'все веб-шаги выполнены настоящим Chromium');
    const after = await api(B, 'GET', `vm/${vm.id}/config`);
    ok(after.hostname === 'test-collector', 'конфигурация ВМ изменена: ' + after.hostname);
    ok(after.domainController === '10.99.1.10', 'подставлено значение параметра контроллера домена');
    ok(after.configured === true, 'ВМ отмечена как настроенная');
    const stored = await api(B, 'GET', 'scenarios/' + sc.id);
    const secretParam = stored.params.find(p => p.secret);
    ok(secretParam && !secretParam.example, 'секретный параметр не хранит пример значения');
    ok(!stored.stages.some(st => st.steps.some(x => x.value === 'secret')), 'значение пароля не попало в шаги сценария');

    console.log('\n4. Ошибки и журнал');
    const logs = await api(B, 'GET', 'logs?limit=50');
    ok(logs.some(l => l.source === 'run'), 'движок пишет журнал выполнения');
    const bad = await fetch(B + '/api/runs', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ standId: 'нет-такого', scenarioId: sc.id }) });
    ok(bad.status === 400, 'запуск на несуществующем стенде отклонён');

    console.log('\n5. Полный сценарий с этапами ОС и продукта');
    const full = boot.scenarios.find(s => s.name === 'Чистая установка PAM');
    const run2 = await api(B, 'POST', 'runs', { standId: stand.id, scenarioId: full.id, vmId: vm.id, values: { hostname: 'full-01', domain_controller: '10.99.1.10', management_server: '10.99.1.20' } });
    let f2 = run2;
    for (let i = 0; i < 90; i++) { await wait(500); f2 = await api(B, 'GET', 'runs/' + run2.id); if (f2.status !== 'running') break; }
    ok(f2.status === 'ok', 'сценарий из трёх этапов выполнен: ' + f2.status);
    ok(f2.stages.map(s => s.name).join(' → ') === 'Установка ОС → Установка продукта → Первоначальная настройка', 'порядок этапов сохранён');
    ok(f2.stages[0].steps.every(s => s.output && s.ms > 0), 'у шагов гипервизора есть вывод и длительность');

    console.log('\n6. Интеграции и пространства');
    const ints = await api(B, 'GET', 'integrations?workspaceId=' + lab.id);
    const grafana = ints.find(i => i.kind === 'grafana');
    const tested = await api(B, 'POST', `integrations/${grafana.id}/test`);
    ok(tested.ok === false, 'проверка пустого адреса сообщает об ошибке');
    await api(B, 'PATCH', 'integrations/' + grafana.id, { url: 'https://grafana.lab.local/d/stands' });
    const tested2 = await api(B, 'POST', `integrations/${grafana.id}/test`);
    ok(tested2.ok === true, 'после указания адреса проверка проходит');
    const acc = boot.workspaces.find(w => w.kind === 'acceptance');
    await api(B, 'PATCH', 'workspaces/' + acc.id, { members: [...acc.members, { name: 'test.user', role: 'viewer' }] });
    const acc2 = (await api(B, 'GET', 'workspaces')).find(w => w.id === acc.id);
    ok(acc2.members.some(m => m.name === 'test.user' && m.role === 'viewer'), 'участник добавлен с правами просмотра');

    console.log('\nAPI: все проверки пройдены\n');
  } finally { await srv.stop(); }
})().catch(e => { console.error('ОШИБКА:', e.message); process.exitCode = 1; });
