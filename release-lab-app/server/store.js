/**
 * Хранилище прототипа: один JSON-файл, атомарная запись, простая модель документа.
 * Заменяется на реальную БД без изменения вызывающего кода — наружу торчат только
 * list/get/insert/update/remove и подписка на изменения.
 */
const fs = require('fs');
const path = require('path');
const { EventEmitter } = require('events');

const FILE = process.env.RL_DB || path.join(__dirname, '..', 'data', 'db.json');
const COLLECTIONS = ['workspaces', 'stands', 'scenarios', 'runs', 'integrations', 'logs'];
const LOG_LIMIT = 800;

const bus = new EventEmitter();
bus.setMaxListeners(100);

let db = null;
let saveTimer = null;

function empty() {
  const o = { version: 1, createdAt: new Date().toISOString() };
  COLLECTIONS.forEach(c => { o[c] = []; });
  return o;
}

function load() {
  if (db) return db;
  try {
    db = JSON.parse(fs.readFileSync(FILE, 'utf8'));
    COLLECTIONS.forEach(c => { if (!Array.isArray(db[c])) db[c] = []; });
  } catch {
    db = empty();
    persistNow();
  }
  return db;
}

function persistNow() {
  fs.mkdirSync(path.dirname(FILE), { recursive: true });
  const tmp = FILE + '.tmp';
  fs.writeFileSync(tmp, JSON.stringify(db, null, 2));
  fs.renameSync(tmp, FILE);
}

function save() {
  if (saveTimer) return;
  saveTimer = setTimeout(() => { saveTimer = null; try { persistNow(); } catch (e) { console.error('сохранение не удалось:', e.message); } }, 120);
}

const uid = p => p + '_' + Math.random().toString(36).slice(2, 8) + Date.now().toString(36).slice(-3);
const clone = o => JSON.parse(JSON.stringify(o));

function emit(kind, collection, doc) {
  bus.emit('change', { kind, collection, id: doc && doc.id, doc: doc ? clone(doc) : null });
}

const api = {
  bus,
  uid,
  file: FILE,
  raw: () => load(),

  list(collection, filter = {}) {
    load();
    return db[collection].filter(d => Object.entries(filter).every(([k, v]) => d[k] === v)).map(clone);
  },
  get(collection, id) {
    load();
    const d = db[collection].find(x => x.id === id);
    return d ? clone(d) : null;
  },
  find(collection, pred) {
    load();
    const d = db[collection].find(pred);
    return d ? clone(d) : null;
  },
  insert(collection, doc) {
    load();
    const d = { id: doc.id || uid(collection.slice(0, 2)), createdAt: new Date().toISOString(), ...doc };
    db[collection].push(d);
    save(); emit('insert', collection, d);
    return clone(d);
  },
  update(collection, id, patch) {
    load();
    const i = db[collection].findIndex(x => x.id === id);
    if (i < 0) return null;
    const next = typeof patch === 'function' ? patch(clone(db[collection][i])) : { ...db[collection][i], ...patch };
    db[collection][i] = { ...next, id, updatedAt: new Date().toISOString() };
    save(); emit('update', collection, db[collection][i]);
    return clone(db[collection][i]);
  },
  remove(collection, id) {
    load();
    const i = db[collection].findIndex(x => x.id === id);
    if (i < 0) return false;
    const [d] = db[collection].splice(i, 1);
    save(); emit('remove', collection, d);
    return true;
  },

  /** Журнал: и события платформы, и вывод выполнения. Пишем кольцевым буфером. */
  log(entry) {
    load();
    const e = { id: uid('lg'), ts: new Date().toISOString(), level: 'info', source: 'platform', ...entry };
    db.logs.push(e);
    if (db.logs.length > LOG_LIMIT) db.logs.splice(0, db.logs.length - LOG_LIMIT);
    save();
    bus.emit('log', clone(e));
    return e;
  },
  logs(filter = {}, limit = 200) {
    load();
    const rows = db.logs.filter(l => Object.entries(filter).every(([k, v]) => l[k] === v));
    return rows.slice(-limit).reverse().map(clone);
  },

  reset() { db = empty(); persistNow(); bus.emit('change', { kind: 'reset', collection: '*' }); },
  isEmpty() { load(); return db.workspaces.length === 0; }
};

module.exports = api;
