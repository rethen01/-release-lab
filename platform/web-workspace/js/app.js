/* Release Lab — новый UI: три экрана (стенды, сценарии, история) + фокус-рекордер.
   Бэкенд и API без изменений; классический UI доступен через шестерёнку. */
(() => {
  'use strict';

  const S = {
    data: null, screen: 'stands', wsFilter: 'all',
    user: null, csrf: null, theme: 'light',
    expanded: new Set(), scenarioOpen: null, runOpen: null,
  };
  const $ = s => document.querySelector(s);
  const esc = s => String(s == null ? '' : s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  function el(tag, attrs = {}, kids = []) {
    const n = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (v == null || v === false) continue;
      if (k === 'class') n.className = v;
      else if (k === 'text') n.textContent = v;
      else if (k === 'html') n.innerHTML = v;
      else if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
      else n.setAttribute(k, v === true ? '' : v);
    }
    for (const k of Array.isArray(kids) ? kids : [kids]) {
      if (k == null) continue;
      n.appendChild(typeof k === 'string' ? document.createTextNode(k) : k);
    }
    return n;
  }

  // ── API ──
  async function req(method, path, body) {
    const headers = {};
    if (body) headers['content-type'] = 'application/json';
    if (S.csrf && method !== 'GET') headers['x-csrf-token'] = S.csrf;
    const r = await fetch('/api/' + path.replace(/^\//, ''), {
      method, headers, body: body ? JSON.stringify(body) : undefined,
    });
    const data = await r.json().catch(() => ({}));
    if (r.status === 401) showLogin('Сессия истекла — войдите снова');
    if (!r.ok) throw new Error(data.error || 'Ошибка запроса ' + r.status);
    return data;
  }
  const api = {
    get: p => req('GET', p),
    post: (p, b) => req('POST', p, b || {}),
    patch: (p, b) => req('PATCH', p, b),
    del: p => req('DELETE', p),
  };

  // ── уведомления и модальные окна ──
  function toast(text, kind = '') {
    const t = el('div', { class: 'toast ' + kind, text });
    $('#toasts').appendChild(t);
    setTimeout(() => { t.style.opacity = '0'; setTimeout(() => t.remove(), 250); }, 3600);
  }

  let modalOk = null;
  function modal({ title, sub = '', body, okText = 'Готово', onOk }) {
    $('#mTitle').textContent = title;
    $('#mSub').textContent = sub;
    const box = $('#mBody');
    box.innerHTML = '';
    if (typeof body === 'string') box.innerHTML = body; else if (body) box.appendChild(body);
    $('#mOk').textContent = okText;
    modalOk = onOk || null;
    $('#modal').classList.remove('hidden');
    const first = box.querySelector('input,select');
    if (first) setTimeout(() => first.focus(), 30);
    return box;
  }
  function closeModal() { const secret=$('#mBody input[data-pve-secret]');if(secret)secret.value='';$('#modal').classList.add('hidden'); modalOk = null; }
  $('#mCancel').addEventListener('click', closeModal);
  $('#modal').addEventListener('click', e => { if (e.target.id === 'modal') closeModal(); });
  $('#mOk').addEventListener('click', async () => {
    if (!modalOk) return closeModal();
    const button=$('#mOk'); if(button.disabled)return;button.disabled=true;
    try { const keep = await modalOk($('#mBody')); if (!keep) closeModal(); }
    catch (e) { toast(e.message, 'err'); } finally { button.disabled=false; }
  });

  let fieldSeq=0;
  function field(label, input) {
    if(!input.id)input.id='ab-field-'+(++fieldSeq);
    return el('div', { class: 'field' }, [el('label', {text:label,for:input.id}), input]);
  }
  function input(attrs = {}) { return el('input', attrs); }

  // ── вход ──
  function showLogin(message) {
    const box = $('#login');
    if (!box.classList.contains('hidden')) return;
    box.innerHTML = '';
    const name = input({ id: 'loginName', autocomplete: 'username' });
    const pass = input({ id: 'loginPass', type: 'password', autocomplete: 'current-password' });
    const msg = el('p', { class: 'sub', text: message || 'Войдите, чтобы продолжить' });
    const card = el('div', { class: 'card' }, [
      el('h1', { text: 'Release Lab' }), msg,
      field('Имя', name), field('Пароль', pass),
      el('button', { class: 'btn primary', text: 'Войти', onclick: doLogin }),
    ]);
    box.appendChild(card);
    box.classList.remove('hidden');
    async function doLogin() {
      try {
        const r = await api.post('auth/login', { name: name.value.trim(), password: pass.value });
        if(S.user&&S.user.name!==r.name){location.reload();return;} S.csrf = r.csrf; S.user = r;
        box.classList.add('hidden');
        await refresh();
        connect();
      } catch (e) { msg.textContent = e.message; }
    }
    pass.addEventListener('keydown', e => { if (e.key === 'Enter') doLogin(); });
    setTimeout(() => name.focus(), 30);
  }

  // ── данные и живые обновления ──
  let refreshTimer = null, refreshSeq=0, appliedRefresh=0;
  async function refresh() {
    const seq=++refreshSeq; const [boot,pipelines]=await Promise.all([api.get('bootstrap'),api.get('pipelines')]); if(seq<appliedRefresh)return; appliedRefresh=seq; S.data={...boot,pipelines};
    renderTop();
    render();
  }
  function scheduleRefresh() {
    if (refreshTimer) return;
    refreshTimer = setTimeout(() => { refreshTimer = null; refresh().catch(() => {}); }, 250);
  }

  let transport = null;
  function connect() {
    let ws;
    try { ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/ws'); }
    catch (e) { return connectSSE(); }
    const timer = setTimeout(() => { try { ws.close(); } catch (e) {} connectSSE(); }, 4000);
    ws.onopen = () => { clearTimeout(timer); transport = 'ws'; connState(true); };
    ws.onmessage = ev => { const m = JSON.parse(ev.data); if (m.t === 'change' || m.t === 'log') scheduleRefresh(); };
    ws.onerror = () => { clearTimeout(timer); connectSSE(); };
    ws.onclose = () => { if (transport === 'ws') { transport = null; connState(false); setTimeout(connect, 2000); } };
  }
  function connectSSE() {
    if (transport === 'sse') return;
    const es = new EventSource('/events');
    es.onopen = () => { transport = 'sse'; connState(true); };
    es.onmessage = ev => { const m = JSON.parse(ev.data); if (m.t === 'change' || m.t === 'log') scheduleRefresh(); };
    es.onerror = () => connState(false);
  }
  function connState(ok) {
    const d = $('#conn .dot');
    d.className = 'dot ' + (ok ? 'ok' : 'error');
    $('#conn').title = ok ? 'Живые обновления подключены' : 'Нет связи с сервером';
  }

  // ── общие помощники ──
  const wsById = id => (S.data.workspaces || []).find(w => w.id === id);
  const visible = rows => S.wsFilter === 'all' ? rows : rows.filter(r => r.workspaceId === S.wsFilter);
  const allVms = () => visible(S.data.stands).flatMap(s => s.vms.map(v => ({ ...v, standName: s.name, standId: s.id, workspaceId: s.workspaceId })));
  const fmtTime = iso => iso ? new Date(iso).toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit', second: '2-digit' }) : '—';
  const fmtDate = iso => iso ? new Date(iso).toLocaleString('ru-RU', { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' }) : '—';
  const fmtMs = ms => ms == null ? '' : ms < 1000 ? ms + ' мс' : (ms / 1000).toFixed(1) + ' с';
  const dot = status => el('span', { class: 'dot ' + (status || '') });
  const STATUS_RU = { ok: 'готово', error: 'ошибка', running: 'выполняется', pending: 'ожидает', skipped: 'пропущен', cancelled: 'отменено', ready: 'готов', created: 'создан', stopped: 'остановлена' };

  // Workspace A+B: the permission boundary stays the original workspace.
  // Product is stored as a stand/scenario field; environments are real workspaces.
  const A = { product: null, ws: null, stand: null, vm: null, checked: new Set(), folded: new Set(), search: '', scenario: null, pipeline: null, pipeStand: null, queue: null, showBlocked: false };
  const B = (text, fn, cls='btn', disabled=false) => el('button',{class:cls,text,onclick:fn,disabled});
  const byId=(a,id)=>(a||[]).find(x=>x.id===id);
  const productOf=s=>s.product||'PAM';
  const workspaceOf=id=>byId(S.data.workspaces,id);
  const canEdit=id=>['owner','editor'].includes((workspaceOf(id)?.members||[]).find(m=>m.name===S.user?.name)?.role);
  const standOf=id=>byId(S.data.stands,id);
  const nodePairs=stands=>stands.flatMap(s=>(s.vms||[]).map(v=>({stand:s,vm:v})));
  const products=()=>[...new Set([...S.data.stands.map(productOf), ...S.data.workspaces.map(w=>w.product||'PAM')])].sort();
  const envs=p=>S.data.workspaces.filter(w=>(w.product||'PAM')===p||S.data.stands.some(s=>s.workspaceId===w.id&&productOf(s)===p));
  const envStands=(p,w)=>S.data.stands.filter(s=>productOf(s)===p&&(!w||s.workspaceId===w));
  function scopeStands(){return envStands(A.product,A.ws).filter(s=>!A.stand||s.id===A.stand)}
  function scopeNodes(){return nodePairs(scopeStands()).filter(x=>!A.vm||x.vm.id===A.vm)}
  function targets(){const ns=scopeNodes();return A.checked.size?ns.filter(x=>A.checked.has(x.vm.id)):ns}
  const roleMatch=(sc,vm)=>!Array.isArray(sc.allowedRoles)||sc.allowedRoles.includes('*')||sc.allowedRoles.includes(vm.role);
  const compatible=(sc,pairs)=>pairs.length>0&&pairs.every(({stand,vm})=>productOf(stand)===productOf(sc)&&roleMatch(sc,vm)&&canEdit(stand.workspaceId));
  const scenarioRoles=sc=>Array.isArray(sc.allowedRoles)?sc.allowedRoles.join(', '):'без ограничения (старый сценарий)';
  const wait=ms=>new Promise(r=>setTimeout(r,ms));
  const simpleName=(str)=>String(str||'').trim();
  function requireText(i,label){const v=simpleName(i.value);if(!v)throw new Error('Укажите '+label);return v;}
  function normalize(){
    const ps=products();
    if(!ps.includes(A.product)){A.product=ps[0]||null;A.ws=null;A.stand=null;A.vm=null;}
    if(A.ws&&!envs(A.product).some(w=>w.id===A.ws)){A.ws=null;A.stand=null;A.vm=null;}
    if(A.stand&&!envStands(A.product,A.ws).some(s=>s.id===A.stand)){A.stand=null;A.vm=null;}
    if(A.vm&&!scopeNodes().some(x=>x.vm.id===A.vm))A.vm=null;
    const valid=new Set(scopeNodes().map(x=>x.vm.id));A.checked=new Set([...A.checked].filter(id=>valid.has(id)));
    S.wsFilter=A.ws||'all';
  }
  function selectScope(p,w=null,s=null,v=null){A.product=p;A.ws=w;A.stand=s;A.vm=v;A.checked.clear();A.showBlocked=false;A.pipeStand=s;S.screen='stands';S.runOpen=null;renderTop();render();}
  const ctxTitle=()=>A.vm?(scopeNodes()[0]?.vm.name||'Узел'):A.stand?(standOf(A.stand)?.name||'Группа'):A.ws?(workspaceOf(A.ws)?.name||'Окружение'):(A.product||'Инфраструктура');
  function folderKey(...x){return JSON.stringify(x)}
  function treeRow(label,depth,active,key,click,children=false,status){
    const row=el('div',{class:'tree-row '+(active?'active':'')});
    row.style.paddingLeft=(7+depth*15)+'px';
    row.appendChild(children?B(A.folded.has(key)?'›':'⌄',()=>{A.folded.has(key)?A.folded.delete(key):A.folded.add(key);renderTree()},'tree-fold'):el('span',{class:'tree-fold empty-fold'}));
    row.appendChild(B(label,click,'tree-label'));
    if(status)row.appendChild(dot(status==='running'?'ok':status));
    return row;
  }
  function renderTree(){
    const root=$('#tree');root.innerHTML='';
    root.appendChild(el('div',{class:'side-heading'},[el('b',{text:'Инфраструктура'}),B('+',newEnvModal,'btn sm')]));
    const search=input({placeholder:'Поиск по инфраструктуре',value:A.search,'aria-label':'Поиск по инфраструктуре'});
    search.addEventListener('input',()=>{A.search=search.value;drawTree();});
    root.appendChild(search);const list=el('div',{class:'tree-list'});root.appendChild(list);
    function drawTree(){list.innerHTML='';const q=A.search.toLowerCase();
      for(const p of products()){const es=envs(p),pk=folderKey(p);if(q&&!(p+' '+es.map(w=>w.name+' '+envStands(p,w.id).flatMap(s=>[s.name,...(s.vms||[]).map(v=>v.name+' '+v.role+' '+v.ip)]).join(' ')).join(' ')).toLowerCase().includes(q))continue;
        list.appendChild(treeRow('▣  '+p,0,A.product===p&&!A.ws,pk,()=>selectScope(p),true));
        if(A.folded.has(pk)&&!q)continue;
        for(const w of es){const gs=envStands(p,w.id),wk=folderKey(p,w.id);if(q&&!(p+' '+w.name+' '+gs.flatMap(s=>[s.name,...(s.vms||[]).map(v=>v.name+' '+v.role+' '+v.ip)]).join(' ')).toLowerCase().includes(q))continue;
          list.appendChild(treeRow('▱  '+w.name,1,A.product===p&&A.ws===w.id&&!A.stand,wk,()=>selectScope(p,w.id),true));
          if(A.folded.has(wk)&&!q)continue;
          for(const s of gs){const sk=folderKey(p,w.id,s.id);if(q&&!(p+' '+w.name+' '+s.name+' '+(s.vms||[]).map(v=>v.name+' '+v.role+' '+v.ip).join(' ')).toLowerCase().includes(q))continue;
            list.appendChild(treeRow('▤  '+s.name,2,A.stand===s.id&&!A.vm,sk,()=>selectScope(p,w.id,s.id),true));
            if(A.folded.has(sk)&&!q)continue;
            for(const v of s.vms||[]){if(q&&!(p+' '+w.name+' '+s.name+' '+v.name+' '+v.role+' '+v.ip).toLowerCase().includes(q))continue;list.appendChild(treeRow(v.name,3,A.vm===v.id,'',()=>selectScope(p,w.id,s.id,v.id),false,v.status));}
          }
        }
      }
      if(!list.children.length)list.appendChild(el('p',{class:'empty',text:'Нет объектов'}));
    }drawTree();
    root.appendChild(el('div',{class:'side-foot'},[B('⚙  Панели дашборда',widgetsModal,'btn'),B('◷  История запусков',()=>go('history'),'btn'),el('p',{class:'sub',text:'Права доступа действуют на уровне окружения. Режим гипервизора: '+(S.data.hypervisor||'неизвестен')})]));
  }
  function renderTop(){
    normalize();renderTree();
    $('#driverLabel').textContent=S.data.hypervisor==='simulation'?'●  Гипервизор: симуляция':'Гипервизор: '+(S.data.hypervisor||'—');
    document.querySelectorAll('#tabs button').forEach(b=>b.classList.toggle('on',b.dataset.screen===S.screen||(S.screen==='os-editor'&&b.dataset.screen==='scenarios')));
  }
  function go(screen){S.screen=screen;renderTop();render();window.scrollTo({top:0})}
  document.querySelectorAll('#tabs button').forEach(b=>b.onclick=()=>go(b.dataset.screen));
  function render(){const root=$('#view');root.innerHTML='';if(!S.data)return;normalize();
    if(S.screen==='pve-lab')renderPveLab(root);else if(S.screen==='stands')renderStands(root);else if(S.screen==='scenarios')renderScenarios(root);else if(S.screen==='pipeline')renderPipeline(root);else if(S.screen==='os-editor')renderOsEditor(root);else renderHistory(root);
    if(A.queue?.running||A.queue?.status)root.appendChild(queuePanel());
  }
  // Experiment state stays in memory; no changes to the scenario DB.
  const PL={settings:null,loaded:false,info:null,vmid:null,busy:false,error:'',image:null,steps:[],final:null,result:null,key:'ret'};
  const pveKeys={ret:'Enter',up:'↑',down:'↓',left:'←',right:'→',tab:'Tab',esc:'Escape',spc:'Space'};
  function plRender(){if(S.screen==='pve-lab')render();}
  async function plCall(fn){
    if(PL.busy)return;PL.busy=true;PL.error='';plRender();
    try{await fn()}catch(e){PL.error=e.message;}finally{PL.busy=false;plRender();}
  }
  function pveLoad(){return plCall(async()=>{
    PL.settings=await api.get('pve-lab/config');
  })}
  function pveInventory(){return plCall(async()=>{
    PL.info=null;
    PL.info=await api.get('pve-lab/inventory');
    if(!PL.info.vms.some(v=>v.vmid===PL.vmid)){
      PL.vmid=PL.info.vms[0]?.vmid??null;
      PL.image=null;PL.steps=[];PL.final=null;PL.result=null;
    }
  })}
  function pveConfigModal(){
    const saved=PL.settings||{};
    const url=input({value:saved.url||'',placeholder:'https://pve:8006',autocomplete:'off'});
    const tokenId=input({value:saved.tokenId||'',placeholder:'user@pve!lab',autocomplete:'off'});
    const secret=input({type:'password','data-pve-secret':'1',autocomplete:'new-password',
      placeholder:saved.configured?'Оставить прежний секрет':'Секрет API-токена'});
    const vmids=input({value:(saved.vmids||[]).join(', '),placeholder:'400, 401',autocomplete:'off'});
    const tls=el('select',{},[
      el('option',{value:'system',text:'Проверять — системные CA'}),
      el('option',{value:'custom',text:'Проверять — свой CA в PEM'}),
      el('option',{value:'insecure',text:'Не проверять — только изолированный homelab'})
    ]);tls.value=saved.tlsMode||'system';
    const pem=el('textarea',{rows:5,placeholder:saved.hasCa?'CA уже сохранён; оставьте пустым для сохранения прежнего':'-----BEGIN CERTIFICATE-----',autocomplete:'off'});
    const caField=field('Публичный CA (PEM)',pem);
    const risk=input({type:'checkbox'});
    const riskBox=el('label',{class:'pl-risk'},[risk,' Понимаю риск: токен может быть перехвачен при подмене Proxmox. Только для выделенной тестовой сети.']);
    function updateTls(){caField.hidden=tls.value!=='custom';riskBox.hidden=tls.value!=='insecure';risk.checked=false;}
    tls.onchange=updateTls; updateTls();
    const secure=location.protocol==='https:'||['localhost','127.0.0.1','[::1]'].includes(location.hostname);
    modal({title:'Настройки Proxmox',sub:'Личное подключение; токен не показывается после сохранения.',
      body:el('div',{},[
        !secure?el('p',{class:'pl-error',text:'Release Lab открыт по HTTP: секрет передаётся серверу без шифрования. Используйте HTTPS или SSH-туннель в доверенной лаборатории.'}):null,
        field('HTTPS URL и порт',url),field('Token ID',tokenId),field('Секрет API-токена',secret),
        field('Разрешённые тестовые VMID (через запятую)',vmids),field('Проверка TLS',tls),caField,riskBox,
        el('p',{class:'sub',text:'Только пустые, отдельно выделенные тестовые ВМ. Права Proxmox ограничьте VM.Audit и VM.Console на конкретные VMID.'})
      ]),okText:'Сохранить и проверить',onOk:async()=>{
        const ids=vmids.value.trim().split(/[\s,;]+/).filter(Boolean);
        if(!ids.length||ids.some(x=>!/^\d+$/.test(x)))throw Error('Укажите VMID через запятую');
        if(tls.value==='insecure'&&!risk.checked)throw Error('Подтвердите риск отключения проверки TLS');
        const result=await api.post('pve-lab/config',{url:url.value.trim(),tokenId:tokenId.value.trim(),
          tokenSecret:secret.value,vmids:ids.map(Number),tlsMode:tls.value,
          caPem:tls.value==='custom'?pem.value.trim():'',confirmInsecure:risk.checked});
        secret.value='';PL.settings=result;PL.info=null;PL.vmid=null;PL.image=null;PL.steps=[];PL.final=null;PL.result=null;
        closeModal();await pveInventory();
      }});
  }
  function pveCapture(){return plCall(async()=>{
    const r=await api.post('pve-lab/experiment',{action:'capture',vmid:PL.vmid});
    PL.result=r;
    if(!r.ok||!r.image)throw new Error(r.message||'Контрольный кадр не получен');
    PL.image=r.image;
  })}
  function pveReplay(){
    const vm=PL.info?.vms.find(v=>v.vmid===PL.vmid);
    if(!vm||!PL.steps.length||!PL.final)return;
    const c=input({placeholder:String(vm.vmid)});
    modal({title:'Настоящее выполнение на ВМ '+vm.vmid,sub:'Движок отправит клавиши в реальный установщик. Проверьте, что ВМ тестовая, имеет пустой диск и открыто начальное меню. Введите VMID для подтверждения.',body:field('VMID',c),okText:'Запустить',onOk:()=>{
      if(c.value.trim()!==String(vm.vmid))throw new Error('VMID не совпадает');
      closeModal();
      plCall(async()=>{PL.result=await api.post('pve-lab/experiment',{action:'replay',vmid:vm.vmid,confirm:c.value.trim(),steps:PL.steps,final:PL.final});if(!PL.result.ok)throw new Error(PL.result.message||'Проверка не прошла')});
    }});
  }
  function plImage(img,alt){return img?el('img',{src:'data:image/png;base64,'+img,alt,class:'pl-image'}):el('div',{class:'pl-empty',text:'Контрольный экран ещё не снят'});}
  function renderPveLab(root){
    root.appendChild(el('div',{class:'wb-heading'},[
      el('div',{},[el('h1',{text:'Лаборатория ОС'}),el('p',{class:'sub',text:'Экспериментальная реальная интеграция Proxmox + os-autoinst. Сценарии платформы не изменяются.'})]),
      badge('Реальный режим · без симуляции','good')
    ]));
    root.appendChild(el('div',{class:'os-warning',text:'Только выделенные тестовые ВМ из разрешённого списка. Запуск и ISO настраиваются в Proxmox; здесь мы проверяем соединение, контрольные экраны и воспроизведение клавиш.'}));
    if(!PL.loaded){PL.loaded=true;queueMicrotask(pveLoad);}
    if(PL.error)root.appendChild(el('div',{class:'pl-error',role:'alert',text:PL.error}));
    root.appendChild(box('1. Подключение Proxmox',[
      el('p',{class:'sub',text:PL.settings?.configured?'Личное подключение настроено: '+PL.settings.url+' · VMID '+PL.settings.vmids.join(', '):'Добавьте Proxmox, API-токен и разрешённые тестовые ВМ прямо в интерфейсе.'}),
      PL.settings?.tlsMode==='insecure'?el('p',{class:'pl-error',text:'Внимание: для этого подключения проверка TLS отключена.'}):null,
      PL.info?el('p',{class:'sub',text:(PL.info.tlsVerified?'Открыто проверенное TLS-соединение':'Сертификат не проверялся')+' · Proxmox '+PL.info.version+' · '+(PL.info.engine?'isotovideo готов':'isotovideo не готов')}):null,
      el('div',{class:'wb-actions'},[
        B(PL.settings?.configured?'Изменить подключение':'Настроить подключение',pveConfigModal,'btn',PL.busy||!PL.settings),
        B(PL.busy?'Выполняется…':PL.info?'Обновить список':'Проверить подключение',pveInventory,'btn primary',PL.busy||!PL.settings?.configured),
        !PL.settings&&!PL.busy?B('Повторить загрузку настроек',pveLoad,'btn'):null
      ]),
      PL.info?.diagnostic?el('p',{class:'pl-error',role:'alert',text:PL.info.diagnostic}):null,
      PL.info&&!PL.info.engine?el('p',{class:'sub',text:(PL.info.engineDiagnostic||'Проверьте os-autoinst, python3-websocket и python3-pil.')+' Проверка API работает независимо от движка.'}):null
    ]));
    if(!PL.info||!PL.info.vms.length)return;
    const chosen=PL.info.vms.find(v=>v.vmid===PL.vmid);
    const sel=el('select',{onchange:e=>{PL.vmid=+e.target.value;PL.image=null;PL.result=null;plRender()}},PL.info.vms.map(v=>el('option',{value:v.vmid,text:v.vmid+' · '+(v.name||'ВМ')+' · '+v.node+' · '+v.status})));
    sel.value=String(PL.vmid??'');sel.disabled=PL.busy;
    const actions=[field('Разрешённая QEMU ВМ',sel),el('p',{class:'sub',text:'Подготовьте пустую тестовую ВМ и запустите её с нужным ISO. Для ручного перехода между экранами используйте отдельную консоль Proxmox.'})];
    if(chosen){
      const u=new URL(PL.info.url);u.searchParams.set('console','kvm');u.searchParams.set('novnc','1');u.searchParams.set('vmid',chosen.vmid);u.searchParams.set('node',chosen.node);
      actions.push(el('a',{class:'btn',href:u.href,target:'_blank',rel:'noopener noreferrer',text:'Открыть консоль Proxmox ↗'}));
    }
    root.appendChild(box('2. ВМ для эксперимента',actions));
    const key=el('select',{onchange:e=>PL.key=e.target.value},Object.entries(pveKeys).map(([v,t])=>el('option',{value:v,text:t})));key.value=PL.key;
    root.appendChild(el('div',{class:'pl-grid'},[
      box('3. Захват реального экрана',[
        el('p',{class:'sub',text:'Закройте ручную VNC-консоль перед захватом: открытие новой сессии может прервать предыдущую.'}),
        plImage(PL.image,'Экран тестовой ВМ'),
        el('div',{class:'wb-actions'},[B('Снять экран',pveCapture,'btn primary',PL.busy||!PL.info.engine||chosen?.status!=='running'),key]),
        el('div',{class:'wb-actions'},[
          B('+ Шаг: ждать этот экран и нажать клавишу',()=>{PL.steps.push({image:PL.image,key:PL.key});plRender()},'btn',PL.busy||!PL.image||PL.steps.length>=4),
          B('Сохранить как конечный экран',()=>{PL.final=PL.image;plRender()},'btn',PL.busy||!PL.image)
        ])
      ]),
      box('4. Экспериментальный сценарий',[
        el('p',{class:'sub',text:'Для каждого шага: os-autoinst ждёт совпадения экрана, только потом отправляет клавишу. До четырёх шагов. Список хранится только до перезагрузки страницы.'}),
        ...PL.steps.map((st,i)=>el('div',{class:'pl-step'},[plImage(st.image,'Шаг '+(i+1)),el('div',{},[el('b',{text:(i+1)+'. Ждать экран → '+pveKeys[st.key]}),B('Удалить',()=>{PL.steps.splice(i,1);plRender()},'btn sm',PL.busy)])])),
        el('p',{class:'sub',text:'Конечное состояние:'}),plImage(PL.final,'Конечный экран'),
        el('div',{class:'wb-actions'},[B('Проверить на выбранной ВМ',pveReplay,'btn primary',PL.busy||!PL.info.engine||!chosen||chosen.status!=='running'||!PL.steps.length||!PL.final),B('Очистить',()=>{PL.steps=[];PL.final=null;PL.image=null;PL.result=null;plRender()},'btn',PL.busy)])
      ])
    ]));
    if(PL.result)root.appendChild(box('5. Результат os-autoinst',[
      badge(PL.result.ok?'Успех подтверждён':'Проверка не пройдена',PL.result.ok?'good':'bad'),
      el('p',{text:PL.result.message||''}),PL.result.diagnostic?el('p',{class:'sub',text:PL.result.diagnostic}):null,el('p',{class:'sub',text:'Код завершения: '+PL.result.exitCode+' · Модули: '+(PL.result.results||[]).join(', ')}),
      PL.result.image?plImage(PL.result.image,'Последний кадр выполнения'):null
    ]));
  }
  const box=(title,body,action=null,sub='')=>el('section',{class:'card wb-card'},[el('div',{class:'wb-head'},[el('div',{},[el('h2',{text:title}),sub?el('p',{class:'sub',text:sub}):null]),action]),el('div',{class:'wb-body'},body)]);
  function heading(root,title,desc,buttons=[]){root.appendChild(el('div',{class:'crumbs',text:[A.product,workspaceOf(A.ws)?.name,standOf(A.stand)?.name,A.vm?scopeNodes()[0]?.vm.name:null].filter(Boolean).join('  ›  ')}));
    root.appendChild(el('div',{class:'wb-heading'},[el('div',{},[el('h1',{text:title}),el('p',{class:'sub',text:desc})]),el('div',{class:'wb-actions'},buttons)]))}
  function badge(text,style=''){return el('span',{class:'wb-badge '+style,text})}
  function vmBadge(v){return badge(v.status==='running'?'Работает':v.status==='error'?'Ошибка':v.status==='stopped'?'Выключен':STATUS_RU[v.status]||v.status||'—',v.status==='running'?'good':v.status==='error'?'bad':'')}
  function currentRuns(){const ids=new Set(scopeStands().map(s=>s.id));return (S.data.runs||[]).filter(r=>ids.has(r.standId)&&(!A.vm||r.vmId===A.vm))}
  function runRows(rows){return rows.length?rows.map(r=>el('div',{class:'wb-event',onclick:()=>{S.runOpen=r.id;go('history')}},[dot(r.status),el('div',{},[el('b',{text:r.scenarioName||'Сценарий'}),el('small',{text:[r.vmName||standOf(r.standId)?.name,STATUS_RU[r.status]||r.status].filter(Boolean).join(' · ')})]),el('small',{text:fmtDate(r.startedAt)})])):[el('p',{class:'empty',text:'Нет выполнений'})]}
  function prefs(){let def={metrics:true,scenarios:true,history:true,pipeline:true};try{return {...def,...JSON.parse(localStorage.getItem('rl_ab_panels:'+S.user.name+':'+A.product+':'+(A.ws||'all'))||'{}')}}catch{return def}}
  function widgetsModal(){const p=prefs(), entries=Object.entries({metrics:'Сводные показатели',scenarios:'Доступные сценарии',history:'Последние события',pipeline:'Конвейер'});const cbs=entries.map(([key,label])=>{const c=input({type:'checkbox',checked:p[key]});c.checked=p[key];return {key,c,label}});modal({title:'Настроить дашборд',sub:'Настройки для '+ctxTitle()+' хранятся в этом браузере.',body:el('div',{},cbs.map(o=>el('label',{class:'wb-check'},[o.c,o.label]))),okText:'Применить',onOk:()=>{localStorage.setItem('rl_ab_panels:'+S.user.name+':'+A.product+':'+(A.ws||'all'),JSON.stringify(Object.fromEntries(cbs.map(o=>[o.key,o.c.checked]))));render()}})}
  function renderMetrics(root){const n=scopeNodes(),r=currentRuns(),rows=[['Узлы',n.length,n.filter(x=>x.vm.status==='running').length+' работают'],['Требуют внимания',n.filter(x=>x.vm.status==='error').length,'узлы с ошибкой'],['Группы',scopeStands().length,'в выбранном контексте'],['Проверки',r.length,r.filter(x=>x.status==='ok').length+' успешно']];root.appendChild(el('div',{class:'wb-metrics'},rows.map(([t,v,d])=>el('div',{class:'card wb-metric'},[el('small',{text:t}),el('strong',{text:v}),el('small',{text:d})]))))}
  function renderStands(root){
    const ns=targets(),w=workspaceOf(A.ws),canAdd=A.ws&&canEdit(A.ws);
    heading(root,ctxTitle(),A.vm?'Управление выбранным узлом':A.stand?'Группа связанных узлов':w?(w.kind==='acceptance'?'Общее окружение приёмки':'Рабочее окружение'):'Обзор продукта',[
      B('+ Окружение',newEnvModal),B('+ Группа',newStandModal,'btn',!S.data.workspaces.some(x=>canEdit(x.id))),
      B('▶ Запустить сценарий',()=>applyMany(ns),'btn primary',!ns.length||!!A.queue?.running||!ns.every(x=>canEdit(x.stand.workspaceId)))
    ]);
    const p=prefs();if(p.metrics)renderMetrics(root);
    const left=el('div',{class:'wb-stack'}),right=el('div',{class:'wb-stack'});
    const groups=scopeStands();
    if(A.vm){const pair=scopeNodes()[0];if(pair)left.appendChild(nodeDetails(pair))}
    else{
      const body=el('div',{},groups.map(s=>groupBox(s)));
      if(!groups.length)body.appendChild(el('p',{class:'empty',text:'Нет групп. Создайте группу узлов в окружении.'}));
      body.appendChild(el('div',{class:'wb-selected'},[el('span',{text:A.checked.size+' выбрано · '+scopeNodes().length+' всего'}),el('div',{class:'wb-actions'},[B('Сбросить',()=>{A.checked.clear();render()},'btn sm',!A.checked.size),B('Запустить выбранные',()=>applyMany(targets()),'btn primary',!A.checked.size||!!A.queue?.running)])]));
      left.appendChild(box('Группы и узлы',body,B('Панели',widgetsModal,'btn sm')));
    }
    if(p.history)left.appendChild(box('Последние события',runRows(currentRuns().slice(0,3)),B('История',()=>go('history'),'btn sm')));
    if(p.scenarios){const all=S.data.scenarios.filter(sc=>productOf(sc)===A.product),good=all.filter(sc=>compatible(sc,ns)),bad=all.filter(sc=>!compatible(sc,ns));const rows=el('div',{},[el('p',{class:'sub',text:'Цель: '+(A.checked.size?'выбранные узлы':ctxTitle())+' · '+ns.length+' узл.'}),...good.map(sc=>scenarioRow(sc,ns,true))]);if(!good.length)rows.appendChild(el('p',{class:'empty',text:'Нет совместимых сценариев. Выберите другой узел или запишите сценарий.'}));if(bad.length){rows.appendChild(B((A.showBlocked?'Скрыть':'Показать')+' неподходящие ('+bad.length+')',()=>{A.showBlocked=!A.showBlocked;render()},'btn sm'));if(A.showBlocked)bad.forEach(sc=>rows.appendChild(scenarioRow(sc,ns,false)))}right.appendChild(box('Доступные сценарии',rows,B('Библиотека',()=>go('scenarios'),'btn sm'),'Проверка роли и продукта на сервере'))}
    if(p.pipeline)right.appendChild(box('Конвейер',[el('p',{class:'sub',text:'Последовательность сценариев с отдельной ролью узла для каждого этапа.'}),B('Открыть конвейер',()=>go('pipeline'),'btn')]));
    root.appendChild(el('div',{class:'wb-grid'},[left,right]));
  }
  function groupBox(s){const nodes=s.vms||[],head=el('div',{class:'group-head'},[el('div',{},[el('b',{text:s.name}),el('small',{text:workspaceOf(s.workspaceId)?.name+' · '+nodes.filter(v=>v.status==='running').length+' из '+nodes.length+' активны'})]),el('div',{class:'wb-actions'},[B('Группа',()=>selectScope(productOf(s),s.workspaceId,s.id),'btn sm'),B('+ Узел',()=>newNodeModal(s),'btn sm',!canEdit(s.workspaceId)),B('▶ Запуск',()=>applyMany(nodePairs([s])),'btn sm',!canEdit(s.workspaceId)||!nodes.length||!!A.queue?.running)])]);
    return el('div',{class:'group-box'},[head,...nodes.map(v=>{const check=input({type:'checkbox','aria-label':'Выбрать '+v.name});check.checked=A.checked.has(v.id);check.onchange=()=>{check.checked?A.checked.add(v.id):A.checked.delete(v.id);render()};return el('div',{class:'node-row'},[check,B(v.name,()=>selectScope(productOf(s),s.workspaceId,s.id,v.id),'node-title'),el('span',{class:'role',text:v.role}),el('span',{class:'mono node-ip',text:v.ip}),el('span',{class:'mono node-ver',text:v.version||'—'}),vmBadge(v),B('▶',()=>applyMany([{stand:s,vm:v}]),'btn sm',!canEdit(s.workspaceId)||!!A.queue?.running)])})])}
  function nodeDetails({stand:s,vm:v}){const writable=canEdit(s.workspaceId),c=v.config||{};return box('Узел · '+v.name,[el('dl',{class:'wb-details'},[['Роль',v.role],['IP',v.ip],['Версия',v.version],['ОС',v.os],['Имя хоста',c.hostname],['Настроен',c.configured?'да':'нет']].flatMap(([k,x])=>[el('dt',{text:k}),el('dd',{text:x||'—'})])),el('div',{class:'wb-actions'},[vmBadge(v),B(v.status!=='running'?'Включить ВМ':'Остановить ВМ',()=>power(s,v,v.status!=='running'?'start':'stop'),'btn',!writable),B('● Открыть рекордер',()=>openRecorder(s,v),'btn primary',!writable)])],B('Группа',()=>selectScope(productOf(s),s.workspaceId,s.id),'btn sm'))}
  function scenarioRow(sc,ns,ok){return el('div',{class:'wb-scenario '+(!ok?'unavailable':'')},[el('div',{class:'sc-badge',text:'☷'}),el('div',{class:'wb-grow'},[el('b',{text:sc.name}),el('small',{text:ok?'Совместимо · '+scenarioRoles(sc):'Не подходит по роли, продукту или правам · '+scenarioRoles(sc)})]),B('Запуск',()=>applyMany(ns,sc),'btn sm',!ok||!!A.queue?.running)])}
  async function power(s,v,action){try{await api.post('stands/'+encodeURIComponent(s.id)+'/vms/'+encodeURIComponent(v.id)+'/power',{action});await refresh();toast('Команда выполнена в режиме '+S.data.hypervisor)}catch(e){toast(e.message,'err')}}
  function newEnvModal(){const prod=input({value:A.product||'',placeholder:'Атлас'}),name=input({placeholder:'Dev / Prod-like / Prod'}),kind=el('select',{},[el('option',{value:'lab',text:'Личное окружение'}),el('option',{value:'acceptance',text:'Совместная приёмка'})]),release=input({placeholder:'необязательно'});modal({title:'Новое окружение',sub:'Можно ввести новый продукт. Права и участники управляются существующим пространством.',body:el('div',{},[field('Продукт',prod),field('Окружение',name),field('Тип',kind),field('Релиз',release)]),okText:'Создать',onOk:async()=>{const p=requireText(prod,'продукт');const w=await api.post('workspaces',{name:requireText(name,'название'),product:p,kind:kind.value,release:release.value});await refresh();selectScope(p,w.id);toast('Окружение создано')}})}
  function newStandModal(){const env=el('select',{},S.data.workspaces.filter(w=>canEdit(w.id)).map(w=>el('option',{value:w.id,text:w.name})));if(A.ws&&canEdit(A.ws))env.value=A.ws;const prod=input({value:A.product||'PAM'}),name=input({placeholder:'Основной кластер'}),ver=input({value:workspaceOf(env.value)?.release||'24.4.0'}),host=input({placeholder:'pve-01.lab.local'}),iso=input({placeholder:'product.iso'}),rows=el('div',{class:'node-add-list'});
    function addRow(n='',r='worker'){const nm=input({placeholder:'Имя узла',value:n}),ro=input({placeholder:'Роль',value:r}),ip=input({placeholder:'IP / автоматически'}),row=el('div',{class:'node-add-row'},[nm,ro,ip]);row.appendChild(B('×',()=>row.remove(),'btn sm'));rows.appendChild(row)}
    addRow('master-01','master');addRow('worker-01','worker');
    modal({title:'Новая группа узлов',sub:'Группа сохраняется в SQLite; гипервизор пока симулируется.',body:el('div',{},[field('Продукт',prod),field('Окружение',env),field('Название группы',name),field('Версия',ver),field('Хост гипервизора',host),field('ISO',iso),el('label',{text:'Узлы · имя / роль / адрес'}),rows,B('+ Ещё узел',()=>addRow(),'btn sm')]),okText:'Создать',onOk:async()=>{const vms=Array.from(rows.children).map(row=>{const [n,r,ip]=row.querySelectorAll('input');return {name:requireText(n,'имя узла'),role:requireText(r,'роль'),ip:ip.value.trim()}});if(!vms.length)throw Error('Добавьте хотя бы один узел');const payload={workspaceId:env.value,product:requireText(prod,'продукт'),name:requireText(name,'название группы'),version:ver.value.trim(),vms};if(host.value.trim())payload.host=host.value.trim();if(iso.value.trim())payload.iso=iso.value.trim();const s=await api.post('stands',payload);await refresh();selectScope(s.product,s.workspaceId,s.id);toast('Группа создана')}})}
  function newNodeModal(s){const name=input({placeholder:'worker-02'}),role=input({value:'worker'}),ip=input({placeholder:'IP / автоматически'}),ver=input({value:s.version||''});modal({title:'Добавить узел · '+s.name,body:el('div',{},[field('Имя',name),field('Роль',role),field('IP',ip),field('Версия',ver)]),okText:'Добавить',onOk:async()=>{await api.post('stands/'+encodeURIComponent(s.id)+'/vms',{name:requireText(name,'имя'),role:requireText(role,'роль'),ip:ip.value.trim(),version:ver.value.trim()});await refresh();toast('Узел добавлен')}})}
  function valueFor(p,vm){const c=vm.config||{};const keys={hostname:'hostname',domain_controller:'domainController',management_server:'managementServer',domain_name:'domain',domain:'domain'};if(p.secret)return '';if(p.key==='hostname')return c.hostname||vm.name||'';return c[keys[p.key]]||p.example||''}
  function chooseRec(sc=null){const pairs=nodePairs(envStands(A.product,A.ws)).filter(x=>canEdit(x.stand.workspaceId)&&(!sc||compatible(sc,[x])));if(!pairs.length){toast('Нет доступных совместимых узлов','err');return}const sel=el('select',{},pairs.map(x=>el('option',{value:x.vm.id,text:x.stand.name+' · '+x.vm.name+' ('+x.vm.role+')'})));if(A.vm)sel.value=A.vm;modal({title:'Выберите узел записи',body:field('Узел',sel),okText:'Открыть',onOk:()=>{const x=pairs.find(x=>x.vm.id===sel.value);if(!x)throw Error('Выберите узел');openRecorder(x.stand,x.vm,sc)}})}
  function applyMany(pairs,chosen=null){
    if(A.queue?.running)return toast('Дождитесь завершения текущей очереди','err');
    const good=S.data.scenarios.filter(sc=>compatible(sc,pairs)&&(!chosen||chosen.id===sc.id));
    if(!good.length)return toast('Нет сценариев, совместимых со всеми выбранными узлами','err');
    const select=el('select',{},good.map(s=>el('option',{value:s.id,text:s.name}))),params=el('div',{});let jobs=[];
    function draw(){jobs=pairs.map(x=>({...x,sc:byId(good,select.value)}));params.innerHTML='';params.appendChild(paramFields(jobs))}
    select.onchange=draw;draw();
    modal({title:'Запуск · '+pairs.length+' узл.',sub:'На каждом узле создаётся отдельный запуск. Гипервизор: '+S.data.hypervisor+'. При ошибке очередь остановится. Не закрывайте вкладку.',body:el('div',{},[field('Совместимый сценарий',select),params]),okText:'Запустить',onOk:()=>{const plan=takePlan(jobs,params);closeModal();runPlan(plan);return true}})
  }
  function paramFields(jobs){return el('div',{class:'job-params'},jobs.map((x,i)=>el('details',{open:jobs.length<=2},[el('summary',{text:x.stand.name+' · '+x.vm.name+' · '+x.sc.name}),...(x.sc.params||[]).map(p=>field(p.label||p.key,input({type:p.secret?'password':'text',autocomplete:'off',value:valueFor(p,x.vm),'data-job':i,'data-key':p.key})))])))}
  function takePlan(jobs,root){return jobs.map((x,i)=>{const values=Object.create(null);root.querySelectorAll('[data-job="'+i+'"]').forEach(n=>values[n.dataset.key]=n.value);return {...x,values}})}
  async function runPlan(plan){
    if(!plan.length||A.queue?.running)return;if(!plan.every(x=>compatible(x.sc,[x])))return toast('Один из шагов не совместим','err');
    const q={running:true,status:'running',items:plan.map(x=>({name:x.sc.name,vm:x.vm.name,status:'pending',runId:null})),stop:false,current:null};A.queue=q;render();
    try {for(let i=0;i<plan.length;i++){
      if(q.stop){q.status='cancelled';break}
      const x=plan[i],item=q.items[i];item.status='running';render();
      // Pass per-node values directly. Never retain them in history, preferences or queue panel.
      const run=await api.post('runs',{standId:x.stand.id,vmId:x.vm.id,scenarioId:x.sc.id,values:x.values});x.values=null;item.runId=run.id;q.current=run.id;
      let r=run;while(r.status==='running'){await wait(850);r=await api.get('runs/'+encodeURIComponent(run.id));}
      item.status=r.status;q.current=null;await refresh();
      if(r.status!=='ok'){q.status=r.status;break}
    }if(q.status==='running')q.status=q.stop?'cancelled':'ok';
    }catch(e){q.status='error';q.error=e.message;const item=q.items.find(x=>x.status==='running');if(item)item.status='error';toast(e.message,'err')}
    finally{plan.forEach(x=>x.values=null);q.running=false;q.current=null;q.items.filter(x=>x.status==='pending').forEach(x=>x.status='skipped');render();refresh().catch(()=>{});}
  }
  function queuePanel(){const q=A.queue;return el('section',{class:'card queue-panel'},[el('div',{class:'wb-head'},[el('b',{text:'Очередь запусков · '+(STATUS_RU[q.status]||q.status)}),q.running?B('Остановить очередь',async()=>{q.stop=true;if(q.current)try{await api.post('runs/'+encodeURIComponent(q.current)+'/cancel',{})}catch(e){toast(e.message,'err')}},'btn sm danger'):B('Закрыть',()=>{A.queue=null;render()},'btn sm')]),el('div',{class:'wb-body'},q.items.map(i=>el('div',{class:'wb-event'},[dot(i.status),el('div',{},[el('b',{text:i.name}),el('small',{text:i.vm})]),i.runId?B(STATUS_RU[i.status]||i.status,()=>{S.runOpen=i.runId;go('history')},'btn sm'):badge(STATUS_RU[i.status]||i.status)]))),q.error?el('p',{class:'sub',text:q.error}):null])}
  function renderScenarios(root){const list=S.data.scenarios.filter(x=>productOf(x)===A.product);if(!list.some(x=>x.id===A.scenario))A.scenario=list[0]?.id||null;const sc=byId(list,A.scenario);
    heading(root,'Сценарии','Конструктор установки ОС и запись веб-настройки',[B('+ Сценарий ОС',()=>openOsEditor(),'btn primary'),B('● Записать веб-сценарий',()=>chooseRec(),'btn')]);
    const left=box('Библиотека',list.length?list.map(s=>el('button',{class:'library-row '+(s.id===A.scenario?'active':''),onclick:()=>{A.scenario=s.id;render()}},[el('b',{text:s.name}),el('small',{text:scenarioRoles(s)+' · '+workspaceOf(s.workspaceId)?.name})])):[el('p',{class:'empty',text:'Нет сценариев для продукта'})]);
    const detail=sc?el('div',{class:'wb-stack'},[box(sc.name,[el('p',{class:'sub',text:sc.description||''}),el('p',{},[badge(productOf(sc),'info'),badge(scenarioRoles(sc))]),el('div',{class:'wb-actions'},[B('Запустить на текущей цели',()=>applyMany(targets(),sc),'btn primary',!compatible(sc,targets())||!!A.queue?.running),B('Роли и описание',()=>editScenario(sc),'btn',!canEdit(sc.workspaceId)),isInfraScenario(sc)?B('Редактор шагов',()=>openOsEditor(sc),'btn',!canEdit(sc.workspaceId)):B('Перезаписать',()=>chooseRec(sc),'btn',!canEdit(sc.workspaceId))])]),box('Этапы и шаги',(sc.stages||[]).map(st=>el('div',{class:'scenario-stage'},[el('h3',{text:st.name}),...(st.steps||[]).map((step,i)=>el('div',{class:'step-row'},[el('span',{class:'n',text:i+1}),el('span',{text:step.title}),el('span',{class:'tag',text:step.type==='infra'?(opBy(step.operation)?.category||step.operation):step.type}),step.param?el('span',{class:'val',text:'параметр: '+step.param}):null]))])))]):box('Сценарий',[el('p',{class:'empty',text:'Создайте сценарий ОС или запишите веб-настройку.'})]);root.appendChild(el('div',{class:'wb-library'},[left,detail]))}
  function editScenario(sc){const n=input({value:sc.name}),roles=input({value:Array.isArray(sc.allowedRoles)?sc.allowedRoles.join(', '):'*'}),desc=input({value:sc.description||''});modal({title:'Настройка сценария',sub:'Допустимые роли через запятую; * — любая роль. Ограничения проверяются бэкендом.',body:el('div',{},[field('Имя',n),field('Допустимые роли',roles),field('Описание',desc)]),okText:'Сохранить',onOk:async()=>{const rs=roles.value.split(',').map(simpleName).filter(Boolean);if(!rs.length)throw Error('Укажите роль');await api.patch('scenarios/'+encodeURIComponent(sc.id),{name:requireText(n,'имя'),allowedRoles:[...new Set(rs)],description:desc.value});await refresh();toast('Сценарий обновлён')}})}
  // Typed OS scenario editor: runtime operations are described by the backend catalog.
  const infraCatalog=()=>Array.isArray(S.data?.infraOperations)?S.data.infraOperations:[];
  const opBy=id=>infraCatalog().find(o=>o.id===id);
  const isInfraScenario=sc=>(sc.stages||[]).length>0&&(sc.stages||[]).every(st=>(st.steps||[]).length>0&&(st.steps||[]).every(x=>x.type==='infra'));
  const cloneJson=x=>JSON.parse(JSON.stringify(x));
  const P=(key,label,example)=>({key,label,example,secret:false});
  function osTemplate(){
    const pair=scopeNodes()[0],stand=pair?.stand;
    const params=[
      P('pve_node','Узел Proxmox','pve'), P('storage','Хранилище','local-lvm'), P('bridge','Сетевой bridge','vmbr0'),
      P('cpu','vCPU',String(pair?.vm.cpu||2)),P('ram_mb','RAM, МБ',String(pair?.vm.ram||4096)),P('disk_gb','Диск, ГБ',String(pair?.vm.disk||32)),
      P('iso','ISO (storage:iso/file.iso)',stand?.iso?.includes(':iso/')?stand.iso:'local:iso/install.iso'),P('snapshot','Имя снапшота','os-installed'),P('check_port','TCP-порт проверки','22')
    ];
    const ref=param=>({param});
    const step=(operation,args={})=>({type:'infra',operation,title:opBy(operation)?.title||operation,args});
    const steps=[
      step('create_vm',{node:ref('pve_node'),storage:ref('storage'),bridge:ref('bridge'),cpu:ref('cpu'),ram_mb:ref('ram_mb'),disk_gb:ref('disk_gb')}),
      step('attach_iso',{iso:ref('iso')}),step('start_vm'),
      step('wait_screen',{expected:'Экран начала установки',timeout_s:'120'}),step('send_key',{key:'Enter'}),
      step('wait_screen',{expected:'Экран подтверждения установки',timeout_s:'120'}),step('send_key',{key:'Enter'}),
      step('wait_install',{expected:'Установка завершена / перезагрузка',timeout_s:'1800'}),step('boot_disk'),
      step('wait_login',{expected:'login:',timeout_s:'300'}),step('get_ip',{timeout_s:'180'}),
      step('check_tcp',{port:ref('check_port'),timeout_s:'60'}),step('snapshot',{snapshot:ref('snapshot')})
    ];
    return {name:'Чистая установка ОС',description:'Установка с ISO, ожидание экранов консоли, DHCP и контрольная точка',allowedRoles:['*'],params,steps};
  }
  function openOsEditor(existing=null){
    if(!infraCatalog().length){toast('Сервер не поддерживает новые инфраструктурные операции. Обновите бинарник.','err');return}
    const available=S.data.workspaces.filter(w=>canEdit(w.id));
    if(!available.length){toast('Нет окружений с правом редактирования','err');return}
    if(existing&&!isInfraScenario(existing)){toast('В этом редакторе доступны сценарии, состоящие только из инфраструктурных шагов','err');return}
    const d=existing?{
      id:existing.id,workspaceId:existing.workspaceId,product:productOf(existing),name:existing.name,
      description:existing.description||'',allowedRoles:cloneJson(existing.allowedRoles||['*']),params:cloneJson(existing.params||[]),
      steps:cloneJson(existing.stages.flatMap(st=>st.steps)),
    }:{...osTemplate(),workspaceId:A.ws&&canEdit(A.ws)?A.ws:available[0].id,product:A.product||'PAM'};
    A.osDraft={...d,selected:0,saving:false};S.screen='os-editor';renderTop();render();window.scrollTo({top:0});
  }
  function renderOsEditor(root){
    const d=A.osDraft;if(!d){S.screen='scenarios';render();return}
    heading(root,d.id?'Редактирование сценария ОС':'Новый сценарий ОС','Конструктор шагов · сохраняется через API в SQLite',[
      B('Назад к сценариям',()=>{if(confirm('Выйти из редактора? Несохранённые изменения пропадут.')){A.osDraft=null;go('scenarios')}}),
      B(d.saving?'Сохранение…':'Сохранить сценарий',saveOsDraft,'btn primary',d.saving)
    ]);
    root.appendChild(el('div',{class:'os-warning'},[el('b',{text:'Режим гипервизора: '+(S.data.hypervisor==='simulation'?'СИМУЛЯЦИЯ':S.data.hypervisor)}),el('span',{text:' Операции консоли и проверка экрана пока эмулируются. Реальные ВМ/ISO не изменяются.'})]));
    function live(label,value,change,attrs={}){const i=input({...attrs,value});i.oninput=()=>change(i.value);return field(label,i)}
    const ws=el('select',{disabled:!!d.id},S.data.workspaces.filter(w=>canEdit(w.id)).map(w=>el('option',{value:w.id,text:w.name})));ws.value=d.workspaceId;ws.onchange=()=>{d.workspaceId=ws.value};
    const settings=box('Настройки',el('div',{class:'os-settings-grid'},[live('Название',d.name,v=>d.name=v),field('Окружение',ws),live('Продукт',d.product,v=>d.product=v,{disabled:!!d.id}),live('Роли (* — любая)',d.allowedRoles.join(', '),v=>d.allowedRoles=v.split(',').map(simpleName).filter(Boolean)),live('Описание',d.description,v=>d.description=v)]));
    const paramRows=el('div',{class:'os-param-list'});
    for(const p of d.params){const name=input({value:p.key,disabled:true}),label=input({value:p.label}),value=input({value:p.example});label.oninput=()=>p.label=label.value;value.oninput=()=>p.example=value.value;paramRows.appendChild(el('div',{class:'os-param-row'},[name,label,value,B('×',()=>{if(d.steps.some(st=>Object.values(st.args||{}).some(v=>v&&typeof v==='object'&&v.param===p.key)))return toast('Параметр используется в шагах','err');d.params=d.params.filter(x=>x!==p);render()},'btn sm')]))}
    const parameterBox=box('Параметры запуска',[el('p',{class:'sub',text:'Значения по умолчанию. При запуске каждого узла их можно изменить.'}),paramRows,B('+ Параметр',()=>{const key=input({placeholder:'например, extra_timeout'}),label=input({placeholder:'Название'}),example=input({placeholder:'Значение по умолчанию'});modal({title:'Новый параметр',body:el('div',{},[field('Ключ',key),field('Подпись',label),field('Значение',example)]),okText:'Добавить',onOk:()=>{const k=requireText(key,'ключ');if(!/^[A-Za-z0-9_-]{1,64}$/.test(k)||d.params.some(p=>p.key===k))throw Error('Ключ должен быть уникальным');d.params.push(P(k,requireText(label,'название'),example.value));render()}})},'btn sm')]);
    const catalog=el('select',{});for(const category of [...new Set(infraCatalog().map(x=>x.category))])catalog.appendChild(el('optgroup',{label:category},infraCatalog().filter(x=>x.category===category).map(o=>el('option',{value:o.id,text:o.title}))));
    function addStep(){if(d.steps.length>=64)return toast('Максимум 64 шага','err');const o=opBy(catalog.value);if(!o)return;d.steps.push({type:'infra',operation:o.id,title:o.title,args:Object.fromEntries(o.args.map(a=>[a.key,a.default]))});d.selected=d.steps.length-1;render()}
    function shiftStep(i,j){if(j<0||j>=d.steps.length)return;[d.steps[i],d.steps[j]]=[d.steps[j],d.steps[i]];d.selected=j;render()}
    const stepList=el('div',{class:'os-step-list'},d.steps.map((st,i)=>el('div',{class:'os-step-row '+(i===d.selected?'active':'')},[B(String(i+1).padStart(2,'0')+'  '+st.title,()=>{d.selected=i;render()},'os-step-title'),badge(opBy(st.operation)?.category||'Неизвестно'),B('↑',()=>shiftStep(i,i-1),'btn sm',i===0),B('↓',()=>shiftStep(i,i+1),'btn sm',i===d.steps.length-1),B('×',()=>{d.steps.splice(i,1);d.selected=Math.min(i,d.steps.length-1);render()},'btn sm danger')])));
    const chosen=d.steps[d.selected],oper=chosen&&opBy(chosen.operation);const argFields=[];
    if(chosen&&oper)for(const a of oper.args){
      const curr=chosen.args[a.key],fromParam=curr&&typeof curr==='object';
      const source=el('select',{},[el('option',{value:'literal',text:'Значение в шаге'}),...d.params.map(p=>el('option',{value:p.key,text:'Параметр: '+p.label}))]);
      source.value=fromParam?curr.param:'literal';
      const control=a.kind==='key'?el('select',{},(a.options||[]).map(k=>el('option',{value:k,text:k}))):input({placeholder:a.default});
      control.value=fromParam?(d.params.find(p=>p.key===curr.param)?.example||''):(curr??a.default);control.disabled=!!fromParam;
      control.oninput=()=>{if(source.value==='literal')chosen.args[a.key]=control.value};
      source.onchange=()=>{chosen.args[a.key]=source.value==='literal'?a.default:{param:source.value};render()};
      argFields.push(el('div',{class:'os-arg'},[el('b',{text:a.label}),source,control]));
    }
    const stepDetail=chosen&&oper?box('Шаг '+(d.selected+1)+' · '+oper.category,[live('Название шага',chosen.title,v=>chosen.title=v),el('p',{class:'sub',text:'Операция: '+oper.title}),...argFields,el('p',{class:'sub',text:'Параметр подставляется при запуске. Консольные действия в текущей версии отличаются от реального CDP-рекордера: они эмулируются.'})]):box('Настройки шага',[el('p',{class:'empty',text:'Выберите шаг слева или добавьте новый.'})]);
    const stepBox=box('Последовательность · '+d.steps.length+' шагов',[stepList,el('div',{class:'os-add'},[catalog,B('+ Добавить',addStep,'btn primary')]),B('Восстановить шаблон с двумя Enter',()=>{if(confirm('Заменить текущие шаги и параметры шаблоном?')){const t=osTemplate();d.params=t.params;d.steps=t.steps;d.selected=0;render()}},'btn sm')]);
    root.appendChild(el('div',{class:'os-context'},settings));root.appendChild(el('div',{class:'os-editor-grid'},[stepBox,el('div',{class:'wb-stack'},[stepDetail,parameterBox])]));
  }
  async function saveOsDraft(){
    const d=A.osDraft;if(!d||d.saving)return;const roles=[...new Set(d.allowedRoles.map(simpleName).filter(Boolean))];
    if(!d.name.trim()||!d.product.trim()||!d.workspaceId||!roles.length||!d.steps.length)return toast('Заполните название, продукт, окружение, роли и шаги','err');
    if(d.params.some(p=>!p.key||!p.label.trim())||d.steps.some(s=>!s.title.trim()))return toast('Заполните подписи параметров и шагов','err');
    d.saving=true;render();
    try{
      const payload={name:d.name.trim(),description:d.description,allowedRoles:roles,params:d.params.map(p=>({...p,secret:false})),stages:[{id:'st_os_install',type:'os',name:'Установка ОС',steps:cloneJson(d.steps)}]};
      const saved=d.id?await api.patch('scenarios/'+encodeURIComponent(d.id),payload):await api.post('scenarios',{...payload,workspaceId:d.workspaceId,product:d.product.trim()});
      A.osDraft=null;A.scenario=saved.id;if(A.product!==productOf(saved)||A.ws!==saved.workspaceId){A.stand=null;A.vm=null;A.checked.clear()}A.product=productOf(saved);A.ws=saved.workspaceId;S.screen='scenarios';await refresh();toast('Сценарий ОС сохранён. Гипервизор пока симулируется.');
    }catch(e){d.saving=false;render();toast(e.message,'err')}
  }

  function pipelineJobs(p,s){const jobs=[];for(const step of p.steps||[]){const sc=byId(S.data.scenarios,step.scenarioId);if(!sc)return {error:'Сценарий удалён или недоступен',jobs:[]};const ns=nodePairs([s]).filter(x=>step.role==='*'||x.vm.role===step.role);if(!compatible(sc,ns))return {error:'Несовместимый этап: '+sc.name+' ('+step.role+')',jobs:[]};jobs.push(...ns.map(x=>({...x,sc})))}return {jobs}}
  function renderPipeline(root){
    const all=S.data.pipelines||[],allowed=all.filter(p=>!A.ws||p.workspaceId===A.ws);if(!allowed.some(p=>p.id===A.pipeline))A.pipeline=allowed[0]?.id||null;const p=byId(allowed,A.pipeline);
    const groups=envStands(A.product,A.ws).filter(s=>!p||s.workspaceId===p.workspaceId);if(!groups.some(s=>s.id===A.pipeStand))A.pipeStand=groups[0]?.id||null;const stand=byId(groups,A.pipeStand),plan=p&&stand?pipelineJobs(p,stand):{jobs:[],error:'Выберите конвейер и группу'};
    heading(root,'Конвейер','Сценарии выполняются последовательно через настоящий API запуска',[B('+ Новый конвейер',()=>pipelineEditor(),'btn primary')]);
    const sel=el('select',{},allowed.map(x=>el('option',{value:x.id,text:x.name})));sel.value=A.pipeline||'';sel.onchange=()=>{A.pipeline=sel.value;render()};
    const target=el('select',{},groups.map(s=>el('option',{value:s.id,text:s.name})));target.value=A.pipeStand||'';target.onchange=()=>{A.pipeStand=target.value;render()};
    const left=box('Конвейер',[field('Выбор',sel),field('Целевая группа',target),...(p?.steps||[]).map((st,i)=>el('div',{class:'pipeline-row'},[el('span',{class:'stepnum',text:i+1}),el('div',{},[el('b',{text:byId(S.data.scenarios,st.scenarioId)?.name||'Сценарий недоступен'}),el('small',{text:'Роль: '+st.role})])])),plan.error?el('p',{class:'notice',text:plan.error}):el('p',{class:'sub',text:plan.jobs.length+' отдельных запусков'}),el('div',{class:'wb-actions'},[B('▶ Запустить конвейер',()=>launchPipeline(plan.jobs),'btn primary',!!plan.error||!plan.jobs.length||!!A.queue?.running),B('Редактировать',()=>pipelineEditor(p),'btn',!p||!canEdit(p.workspaceId)),B('Удалить',()=>{modal({title:'Удалить конвейер?',sub:p.name,okText:'Удалить',onOk:async()=>{await api.del('pipelines/'+encodeURIComponent(p.id));A.pipeline=null;await refresh()}})},'btn danger',!p||!canEdit(p.workspaceId))])]);
    root.appendChild(el('div',{class:'wb-grid'},[left,box('Целевые узлы',stand?(stand.vms||[]).map(v=>el('div',{class:'wb-event'},[el('span',{text:'▤'}),el('div',{},[el('b',{text:v.name}),el('small',{text:v.role})]),vmBadge(v)])):[el('p',{class:'empty',text:'Нет группы'})])]))
  }
  function launchPipeline(jobs){const body=paramFields(jobs);modal({title:'Запустить конвейер',sub:'Каждый этап — отдельное выполнение на узле. Гипервизор: '+S.data.hypervisor+'. Очередь прекращается на первой ошибке. Не закрывайте вкладку.',body,okText:'Запустить',onOk:()=>{const plan=takePlan(jobs,body);closeModal();runPlan(plan);return true}})}
  function pipelineEditor(p){const ws=el('select',{},S.data.workspaces.filter(w=>canEdit(w.id)).map(w=>el('option',{value:w.id,text:w.name})));ws.value=p?.workspaceId||A.ws||ws.value;ws.disabled=!!p;const name=input({value:p?.name||'',placeholder:'Проверка релиза'}),rows=el('div',{class:'node-add-list'});
    function add(st={}){const scs=S.data.scenarios.filter(x=>x.workspaceId===ws.value),sel=el('select',{},scs.map(x=>el('option',{value:x.id,text:x.name}))),r=input({value:st.role||'*',placeholder:'Роль или *'});if(st.scenarioId)sel.value=st.scenarioId;const row=el('div',{class:'pipe-add-row'},[sel,r]);row.appendChild(B('↑',()=>{if(row.previousElementSibling)rows.insertBefore(row,row.previousElementSibling)},'btn sm'));row.appendChild(B('↓',()=>{if(row.nextElementSibling)rows.insertBefore(row.nextElementSibling,row)},'btn sm'));row.appendChild(B('×',()=>row.remove(),'btn sm'));rows.appendChild(row)}
    ws.onchange=()=>{rows.innerHTML='';add()};(p?.steps?.length?p.steps:[{}]).forEach(add);
    modal({title:p?'Редактировать конвейер':'Новый конвейер',sub:'Сценарий и роль для каждого этапа. * — все узлы группы (если все совместимы).',body:el('div',{},[field('Название',name),field('Окружение',ws),rows,B('+ Этап',()=>add(),'btn sm')]),okText:'Сохранить',onOk:async()=>{const steps=Array.from(rows.children).map(row=>({scenarioId:row.querySelector('select').value,role:requireText(row.querySelector('input'),'роль')}));const b={name:requireText(name,'название'),steps};if(p){await api.patch('pipelines/'+encodeURIComponent(p.id),b);A.pipeline=p.id}else{const rec=await api.post('pipelines',{...b,workspaceId:ws.value});A.pipeline=rec.id}await refresh();toast('Конвейер сохранён')}})}

  // ── экран: история ──
  function renderHistory(root) {
    root.appendChild(el('div', { class: 'screen-head' }, [
      el('h1', { text: 'История' }),
      el('span', { class: 'sub', text: 'Выполнения и журнал' }),
    ]));
    const runs = S.data.runs.filter(r=>!A.ws||r.workspaceId===A.ws).filter(r=>!A.stand||r.standId===A.stand);
    const list = el('div', { class: 'run-list' });
    if (!runs.length) list.appendChild(el('div', { class: 'card empty', text: 'Выполнений пока не было.' }));
    for (const r of runs) {
      const row = el('div', { class: 'card run-row', onclick: () => { S.runOpen = S.runOpen === r.id ? null : r.id; render(); } }, [
        el('div', { class: 'line' }, [
          dot(r.status),
          el('b', { text: r.scenarioName || 'Сценарий' }),
          el('span', { class: 'sub', text: STATUS_RU[r.status] || r.status }),
          r.status === 'running' ? el('button', { class: 'btn sm danger', text: 'Отменить', onclick: async e => { e.stopPropagation(); await api.post(`runs/${r.id}/cancel`, {}); toast('Команда отмены отправлена'); refresh(); } }) : null,
          el('span', { class: 'when', text: fmtDate(r.startedAt) }),
        ]),
        el('div', { class: 'what', text: `${r.standName || ''} · ${r.vmName || ''} · ${r.trigger || ''}` }),
      ]);
      list.appendChild(row);
      if (S.runOpen === r.id) list.appendChild(timeline(r));
    }
    root.appendChild(list);

    const logs = (S.data.logs || []).filter(l=>!A.ws||l.workspaceId===A.ws).slice(0, 50);
    const block = el('div', { class: 'logs-block' }, [el('h2', { text: 'Журнал' })]);
    const card = el('div', { class: 'card', style: 'padding: 10px 16px' });
    for (const l of logs) {
      card.appendChild(el('div', { class: 'log-row' }, [
        el('span', { class: 't', text: fmtTime(l.ts) }),
        dot(l.level === 'error' ? 'error' : l.level === 'warn' ? 'running' : 'ok'),
        el('span', { class: 'src', text: l.source }),
        el('span', { text: l.text }),
      ]));
    }
    block.appendChild(card);
    root.appendChild(block);
  }

  function timeline(r) {
    const box = el('div', { class: 'card timeline' });
    for (const st of r.stages || []) {
      const block = el('div', { class: 'stage-block' }, [
        el('div', { class: 'stage-name' }, [dot(st.status), el('span', { text: st.name })]),
      ]);
      for (const s of st.steps || []) {
        block.appendChild(el('div', { class: 't-step' }, [
          el('span', { class: 'st ' + (s.status || ''), text: STATUS_RU[s.status] || s.status || '' }),
          el('span', { text: s.title }),
          el('span', { class: 'ms', text: fmtMs(s.ms) }),
        ]));
        if (s.output) block.appendChild(el('pre', { text: s.output }));
      }
      box.appendChild(block);
    }
    return box;
  }

  // ── рекордер (фокус-режим) ──
  const paramKey = a => {
    const l = a.locator || {};
    if (l.strategy === 'testid') return l.value.replace(/-/g, '_');
    if (l.strategy === 'css' && String(l.value).startsWith('#')) return l.value.slice(1).replace(/-/g, '_');
    return 'param_' + (a.id || '');
  };

  function openRecorder(stand, vm, scenario) {
    const R = { actions: [], recording: false, ws: null, vw: 1920, vh: 1080 };
    const root = $('#recorder');
    root.innerHTML = '';
    root.classList.remove('hidden');

    const recDot = el('span', { class: 'rec-dot' });
    const recBtn = el('button', { class: 'btn primary', text: '● Записать', disabled:true });
    const stopBtn = el('button', { class: 'btn', text: '■ Остановить', disabled: true });
    const saveBtn = el('button', { class: 'btn primary', text: 'Сохранить', disabled: true });
    const closeBtn = el('button', { class: 'btn', text: 'Закрыть' });
    const top = el('div', { class: 'rec-top' }, [
      recDot, el('b', { text: vm.name }),
      el('span', { class: 'sub', text: stand.name + ' · ' + vm.role }), el('span',{class:'sub',id:'recDimensions',text:'1920 × 1080 · ожидаем кадр'}),
      el('div', { class: 'spacer' }), recBtn, stopBtn, saveBtn, closeBtn,
    ]);

    const img = el('img', { alt: 'Экран браузера стенда', style: 'display:none' });
    img.onload=()=>{const size=root.querySelector('#recDimensions');if(size)size.textContent='Кадр '+img.naturalWidth+' × '+img.naturalHeight+' · CDP';};
    const ph = el('span', { class: 'ph', text: 'Запускаю Chromium и открываю веб-интерфейс ВМ…' });
    const screen = el('div', { class: 'rec-screen', tabindex: '0' }, [ph, img]);
    const hint = el('div', { class: 'rec-hint', text: 'Кликните по экрану и работайте как обычно: мышь, клавиатура, колесо. Действия появляются справа.' });
    const view = el('div', { class: 'rec-view' }, [screen, hint]);

    const count = el('span', { class: 'count', text: '0' });
    const stepsList = el('div', { class: 'list' }, [el('div', { class: 'rec-empty', text: 'Нажмите «Записать» и пройдите настройку продукта.' })]);
    const stepsPane = el('div', { class: 'rec-steps' }, [
      el('div', { class: 'head' }, [el('b', { text: 'Записанные действия' }), count]),
      stepsList,
    ]);
    root.appendChild(el('div', { class: 'rec-body' }, [view, stepsPane]));
    root.insertBefore(top, root.firstChild);

    function drawSteps() {
      count.textContent = String(R.actions.length);
      saveBtn.disabled = !R.actions.length || R.recording;
      stepsList.innerHTML = '';
      if (!R.actions.length) {
        stepsList.appendChild(el('div', { class: 'rec-empty', text: R.recording ? 'Жду первое действие в странице продукта…' : 'Нажмите «Записать» и пройдите настройку продукта.' }));
        return;
      }
      R.actions.forEach((a, i) => {
        const row = el('div', { class: 'rec-step' }, [
          el('div', { class: 'l1' }, [
            el('span', { class: 'n', text: String(i + 1).padStart(2, '0') }),
            el('span', { class: 'title', text: a.title || a.type }),
            el('span', { class: 'tag', text: a.type, style: 'margin-left:auto' }),
          ]),
        ]);
        if (a.type === 'fill' || a.type === 'select') {
          const isParam = a.secret || !!a._param;
          const cb = input({ type: 'checkbox' });
          cb.checked = isParam;
          cb.disabled = !!a.secret;
          const name = input({ class: 'p-name', value: a._param || paramKey(a) });
          name.style.display = isParam ? '' : 'none';
          cb.addEventListener('change', () => { a._param = cb.checked ? name.value.trim() : null; name.style.display = cb.checked ? '' : 'none'; });
          name.addEventListener('input', () => { if (cb.checked) a._param = name.value.trim(); });
          row.appendChild(el('div', { class: 'l2' }, [
            el('code', { text: a.secret ? '•••••••• (секрет)' : (a.value || '—') }),
            el('label', { class: 'p-toggle' }, [cb, el('span', { text: 'параметр' })]),
          ]));
          row.appendChild(name);
        }
        stepsList.appendChild(row);
      });
    }

    function setRec(on) {
      R.recording = on;
      recDot.classList.toggle('on', on);
      recBtn.disabled = on;
      stopBtn.disabled = !on;
      drawSteps();
    }

    // транспорт
    const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/recorder/ws');
    R.ws = ws;
    const send = o => { if (ws.readyState === 1) ws.send(JSON.stringify(o)); };
    ws.onmessage = ev => {
      const m = JSON.parse(ev.data);
      if (m.t === 'hello') send({ t: 'open', url: `/product/${vm.id}` });
      else if (m.t === 'ready') ph.textContent = 'Страница открыта, жду первый кадр…';
      else if (m.t === 'frame') {
        R.vw = m.w || R.vw; R.vh = m.h || R.vh; const size = root.querySelector('#recDimensions'); if(size) size.textContent='Холст '+R.vw+' × '+R.vh+' · CDP';
        img.src = 'data:image/jpeg;base64,' + m.data;
        if (img.style.display !== 'block') { img.style.display = 'block'; ph.style.display = 'none'; recBtn.disabled=false; }
      }
      else if (m.t === 'action') {
        const a = {...m.action,id:m.action.id||'a'+(R.actions.length+1)};
        if (a.secret) a._param = paramKey(a);
        R.actions.push(a);
        drawSteps();
      }
      else if (m.t === 'action-update') { if (R.actions[m.index]) { R.actions[m.index].value = m.action.value; drawSteps(); } }
      else if(m.t==='rec-state')setRec(!!m.on);
      else if(m.t==='actions' && Array.isArray(m.actions)){const previous=R.actions;R.actions=m.actions.map((a,i)=>{const row={...a,id:a.id||'a'+(i+1)};return {...row,_param:previous[i]?._param||(a.secret?paramKey(row):null)}});setRec(false);toast('Записано шагов: '+R.actions.length);}
      else if (m.t === 'error') toast(m.message, 'err');
    };
    ws.onclose = () => { if (!root.classList.contains('hidden')) toast('Связь с браузером стенда потеряна', 'err'); };

    // ввод пользователя
    const coords = e => {
      const r = img.getBoundingClientRect();
      return { x: Math.max(0,Math.min(R.vw-1,Math.round((e.clientX-r.left)/r.width*R.vw))), y: Math.max(0,Math.min(R.vh-1,Math.round((e.clientY-r.top)/r.height*R.vh))) };
    };
    img.addEventListener('mousedown', e => { screen.focus(); send({ t: 'mouse', kind: 'mousePressed', ...coords(e), clickCount: e.detail || 1 }); e.preventDefault(); });
    img.addEventListener('mouseup', e => send({ t: 'mouse', kind: 'mouseReleased', ...coords(e), clickCount: e.detail || 1 }));
    let lastMove = 0;
    img.addEventListener('mousemove', e => { const n = Date.now(); if (n - lastMove < 60) return; lastMove = n; send({ t: 'mouse', kind: 'mouseMoved', ...coords(e), buttons: e.buttons }); });
    img.addEventListener('wheel', e => { e.preventDefault(); send({ t: 'mouse', kind: 'mouseWheel', ...coords(e), deltaX: e.deltaX, deltaY: e.deltaY }); }, { passive: false });
    img.addEventListener('contextmenu', e => e.preventDefault());
    screen.addEventListener('keydown', e => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v') return;
      e.preventDefault();
      const plain = !e.ctrlKey && !e.metaKey;
      const text = plain && e.key.length === 1 ? e.key : (plain && e.key === 'Enter' ? '\r' : undefined);
      send({ t: 'key', kind: 'down', key: e.key, code: e.code, keyCode: e.keyCode, text, shift: e.shiftKey, ctrl: e.ctrlKey, alt: e.altKey, meta: e.metaKey });
    });
    screen.addEventListener('keyup', e => { e.preventDefault(); send({ t: 'key', kind: 'up', key: e.key, code: e.code, keyCode: e.keyCode }); });
    screen.addEventListener('paste', e => { const t = (e.clipboardData || window.clipboardData).getData('text'); if (t) { e.preventDefault(); send({ t: 'insert', text: t }); } });

    recBtn.addEventListener('click', () => { R.actions = []; recBtn.disabled=true; send({ t: 'rec', on: true }); screen.focus(); });
    stopBtn.addEventListener('click', () => { stopBtn.disabled=true; saveBtn.disabled=true; send({ t: 'stop' }); });
    closeBtn.addEventListener('click', closeRecorder);

    saveBtn.addEventListener('click', () => {
      const steps = [], params = [];
      for (const a of R.actions) {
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
      }
      const name = input({ value: scenario ? scenario.name : 'Настройка ' + vm.name });
      const roles=input({value:scenario?.allowedRoles?.join(', ')||vm.role});
      modal({
        title: 'Сохранить сценарий', sub: 'Значения, отмеченные как параметры, подставляются при каждом выполнении.',
        body: el('div',{},[field('Название', name),field('Допустимые роли (через запятую)',roles)]), okText: 'Сохранить',
        onOk: async () => {
          if (scenario) {
            const stages = scenario.stages.map(st => st.type === 'config' ? { ...st, steps } : st);
            await api.patch('scenarios/' + scenario.id, { stages, params, name: name.value.trim(), allowedRoles:roles.value.split(',').map(simpleName).filter(Boolean) });
          } else {
            await api.post('scenarios', {
              name: name.value.trim() || 'Сценарий', workspaceId: stand.workspaceId, product:productOf(stand), allowedRoles:roles.value.split(',').map(simpleName).filter(Boolean), params,
              stages: [{ id: 'st_conf', type: 'config', name: 'Первоначальная настройка', steps }],
            });
          }
          toast('Сценарий сохранён');
          closeRecorder();
          refresh();
        },
      });
    });

    function closeRecorder() {
      root.classList.add('hidden');
      try { ws.close(); } catch (e) {}
      root.innerHTML = '';
    }
    drawSteps();
  }

  // ── шестерёнка ──
  const gear = $('#gearMenu');
  $('#gearBtn').addEventListener('click', e => {
    e.stopPropagation();
    if (!gear.classList.contains('hidden')) { gear.classList.add('hidden'); return; }
    gear.innerHTML = '';
    const u = S.user || {};
    gear.appendChild(el('div', { class: 'who' }, [el('b', { text: u.displayName || u.name || '' }), el('span', { text: u.name || '' })]));
    gear.appendChild(el('button', { class: 'item', text: 'Тема: ' + (S.theme === 'dark' ? 'тёмная' : 'светлая'), onclick: () => {
      S.theme = S.theme === 'dark' ? 'light' : 'dark';
      document.documentElement.dataset.theme = S.theme;
      try { localStorage.setItem('rl_theme', S.theme); } catch (e) {}
      gear.classList.add('hidden');
    } }));
    gear.appendChild(el('button', { class: 'item', text: 'Сменить пароль', onclick: () => { gear.classList.add('hidden'); passwordModal(); } }));
    gear.appendChild(el('button', { class: 'item', text: 'Предыдущий упрощённый интерфейс', onclick:async()=>{await api.post('ui',{mode:'new'});location.reload();} }));
    gear.appendChild(el('button', { class: 'item', text: 'Классический интерфейс', onclick: async () => { await api.post('ui', { mode: 'classic' }); location.reload(); } }));
    gear.appendChild(el('button', { class: 'item', text: 'Выйти', onclick: async () => { try { await api.post('auth/logout', {}); } catch (e) {} location.reload(); } }));
    gear.classList.remove('hidden');
  });
  document.addEventListener('click', e => { if (!gear.contains(e.target) && e.target.id !== 'gearBtn') gear.classList.add('hidden'); });

  function passwordModal() {
    const cur = input({ type: 'password', autocomplete: 'current-password' });
    const next = input({ type: 'password', autocomplete: 'new-password' });
    modal({
      title: 'Сменить пароль', sub: 'Минимум 8 символов.',
      body: el('div', {}, [field('Текущий пароль', cur), field('Новый пароль', next)]),
      okText: 'Сменить',
      onOk: async () => { await api.post('auth/password', { current: cur.value, next: next.value }); toast('Пароль изменён'); },
    });
  }

  window.addEventListener('beforeunload',event=>{if(A.queue?.running){event.preventDefault();event.returnValue='';}});
  // ── старт ──
  try { const t = localStorage.getItem('rl_theme'); if (t) { S.theme = t; document.documentElement.dataset.theme = t; } } catch (e) {}
  (async () => {
    try {
      const me = await api.get('auth/me');
      S.user = me; S.csrf = me.csrf;
      await refresh();
      connect();
    } catch (e) {
      if(S.user){toast('Ошибка загрузки: '+e.message,'err');$('#view').textContent='Не удалось загрузить данные. Проверьте /api/bootstrap и /api/pipelines, затем обновите страницу.';}else showLogin();
    }
  })();
})();