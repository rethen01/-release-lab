/* Старт приложения: загрузка данных, выбор пространства из ссылки, подключение обновлений. */
(async function () {
  try {
    await RL.refresh(false);
    const q = new URLSearchParams(location.search);
    if (q.get('workspace') && RL.state.data.workspaces.some(w => w.id === q.get('workspace'))) RL.state.wsId = q.get('workspace');
    RL.go(q.get('view') || 'stands');
    RL.connect();
  } catch (e) {
    document.querySelector('#view').innerHTML = '<div class="card"><div class="empty">Не удалось связаться с сервером: ' + RL.esc(e.message) + '<br>Запусти <span class="mono">node server/index.js</span> и обнови страницу.</div></div>';
  }
})();
