/* Старт приложения: вход (фаза 3), загрузка данных, подключение обновлений. */
(function () {
  function showLogin(message) {
    if (document.getElementById('loginOverlay')) return;
    const ov = RL.el('div', {
      id: 'loginOverlay',
      style: 'position:fixed;inset:0;background:#0d1015;display:flex;align-items:center;justify-content:center;z-index:1000'
    });
    const card = RL.el('div', { class: 'card', style: 'width:340px;padding:28px' });
    card.innerHTML =
      '<h1 style="margin-bottom:6px">Release Lab</h1>' +
      '<p class="sub" id="loginMsg" style="margin-bottom:18px">' + RL.esc(message || 'Войдите, чтобы продолжить') + '</p>' +
      '<div class="field"><label>Имя</label><input id="loginName" autocomplete="username"></div>' +
      '<div class="field"><label>Пароль</label><input id="loginPass" type="password" autocomplete="current-password"></div>' +
      '<button class="btn primary" id="loginBtn" style="width:100%">Войти</button>';
    ov.appendChild(card);
    document.body.appendChild(ov);
    const doLogin = async () => {
      const name = document.getElementById('loginName').value.trim();
      const pass = document.getElementById('loginPass').value;
      try {
        const r = await RL.api.post('auth/login', { name, password: pass });
        RL.state.csrf = r.csrf;
        RL.state.user = r;
        ov.remove();
        await start();
      } catch (e) {
        document.getElementById('loginMsg').textContent = e.message;
      }
    };
    card.querySelector('#loginBtn').addEventListener('click', doLogin);
    card.querySelector('#loginPass').addEventListener('keydown', e => { if (e.key === 'Enter') doLogin(); });
    setTimeout(() => document.getElementById('loginName').focus(), 30);
  }
  RL.api.loginRequired = () => showLogin('Сессия истекла — войдите снова');

  function paintUser() {
    const foot = document.querySelector('.side-foot');
    if (!foot || document.getElementById('userChip')) return;
    const u = RL.state.user || {};
    const chip = RL.el('div', { class: 'chip', id: 'userChip', text: u.displayName || u.name || '' });
    const out = RL.el('button', { class: 'theme-btn', id: 'logoutBtn', html: '<span>Выйти</span>' });
    out.addEventListener('click', async () => {
      try { await RL.api.post('auth/logout', {}); } catch (e) { /* ignore */ }
      location.reload();
    });
    foot.insertBefore(chip, foot.firstChild);
    foot.appendChild(out);
  }

  async function start() {
    await RL.refresh(false);
    const q = new URLSearchParams(location.search);
    if (q.get('workspace') && RL.state.data.workspaces.some(w => w.id === q.get('workspace'))) RL.state.wsId = q.get('workspace');
    RL.go(q.get('view') || 'stands');
    RL.connect();
    paintUser();
  }

  (async () => {
    try {
      const me = await RL.api.get('auth/me');
      RL.state.csrf = me.csrf;
      RL.state.user = me;
      await start();
    } catch (e) {
      showLogin();
    }
  })();
})();