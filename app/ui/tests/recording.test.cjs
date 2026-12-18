const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

function page() {
  const motion = { matches: false };
  const source = fs.readFileSync(path.join(__dirname, '../app.js'), 'utf8');
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) nodes.set(id, {
      textContent: '', value: '', hidden: true, dataset: {}, attributes: new Set(),
      toggleAttribute(name, on) { if (on) this.attributes.add(name); else this.attributes.delete(name); },
      style: { setProperty(name, value) { this[name] = value; }, removeProperty(name) { delete this[name]; } },
      classList: { add() {}, remove() {} },
      querySelector: () => node('key'), querySelectorAll: () => [], getBoundingClientRect() { return {}; },
      setAttribute() {}, getAttribute() { return ''; },
    });
    return nodes.get(id);
  };
  const listeners = new Map();
  let now = 1000;
  const intervals = new Set();
  const context = vm.createContext({
    window: { __TAURI__: { core: { invoke() {} }, event: { listen(name, fn) { listeners.set(name, fn); } } } },
    document: { querySelector: () => node('capsule'), getElementById: node, createElement: () => node('pending') },
    matchMedia: () => motion, getComputedStyle: () => ({ getPropertyValue: () => '', transform: 'none' }),
    performance: { now: () => now },
    setInterval(fn) { intervals.add(fn); return fn; }, clearInterval(fn) { intervals.delete(fn); },
    setTimeout() {}, clearTimeout() {}, requestAnimationFrame() { return 1; }, cancelAnimationFrame() {},
    stopSettling() {}, focusRequest: null, round: 0,
  });
  vm.runInContext(source.slice(0, source.indexOf('// A short confirmation')), context);
  const meter = source.slice(source.indexOf("listen('level',"), source.indexOf('\nfunction applyLook'));
  vm.runInContext(meter, context);
  return {
    send(value) { context.next = { message: '', text: '', ...value }; vm.runInContext('receive(next)', context); },
    level(value) { listeners.get('level')({ payload: value }); },
    reduce(on) { motion.matches = on; motion.onchange?.(); },
    animating() { return vm.runInContext('!!frame', context); },
    advance(ms) { now += ms; intervals.forEach(fn => fn()); },
    status: () => node('status').textContent,
    edge: () => node('capsule').dataset.edge,
    capturing: () => node('capsule').attributes.has('data-capturing'),
    meter: () => node('level').style.transform,
    signal: () => node('level').attributes.has('data-signal'),
    layout(value) { node('capsule').dataset.layout = value; },
    bars() { vm.runInContext('follow()', context); return node('key').style['--level']; },
    intervals: () => intervals.size,
  };
}

test('capture starts the timer before provider readiness and messages do not restart it', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 1, capturing: false, message: '準備中…' });
  p.advance(5000);
  assert.equal(p.status(), '準備中…');
  assert.equal(p.intervals(), 0);
  p.send({ state: 'recording', recording_id: 1, capturing: true, message: '等待連線' });
  p.advance(2000);
  assert.equal(p.status(), '00:02');
  p.send({ state: 'recording', recording_id: 1, capturing: true, message: '可以說話' });
  p.advance(1000);
  assert.equal(p.status(), '00:03');
  assert.equal(p.intervals(), 1);
  p.send({ state: 'working', recording_id: 1, capturing: false });
  assert.equal(p.intervals(), 0);
});

test('real levels rise and fall, and stopped or superseded rounds cannot move the meter', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  p.level({ recording_id: 1, peak: 0 });
  assert.equal(p.meter(), 'scaleX(0.000)');
  p.level({ recording_id: 1, peak: 0.25 });
  assert.equal(p.meter(), 'scaleX(0.500)');
  assert.equal(p.bars(), '0.500');
  p.advance(200);
  assert.equal(p.bars(), '0.425');
  assert.equal(p.meter(), 'scaleX(0.000)');
  p.level({ recording_id: 1, peak: 0 });
  assert.equal(p.meter(), 'scaleX(0.000)');
  p.send({ state: 'idle', recording_id: 2, capturing: false });
  assert.equal(p.meter(), '');
  p.level({ recording_id: 1, peak: 1 });
  assert.equal(p.meter(), '');
  p.send({ state: 'recording', recording_id: 3, capturing: true });
  p.level({ recording_id: 1, peak: 1 });
  assert.equal(p.bars(), '0.000');
  p.advance(1000);
  p.send({ state: 'error', recording_id: 1, capturing: false, message: '舊錯誤' });
  assert.equal(p.status(), '00:01');
});

test('the meter distinguishes quiet input, clamps peaks and starts every round empty', () => {
  const p = page();
  p.layout('compact');
  p.send({ state: 'recording', recording_id: 4, capturing: true });
  const width = peak => {
    p.level({ recording_id: 4, peak });
    return Number(p.meter().slice(7, -1));
  };
  assert.equal(width(0), 0);
  assert.equal(p.signal(), false);
  const quiet = width(0.001);
  assert.ok(quiet > 0.1 && quiet < width(0.004));
  assert.equal(p.signal(), true);
  p.advance(200);
  assert.equal(p.signal(), false);
  assert.equal(p.meter(), 'scaleX(0.000)');
  assert.equal(width(2), 1);
  p.send({ state: 'recording', recording_id: 5, capturing: true });
  assert.equal(p.signal(), false);
  assert.equal(p.meter(), '');
  p.level({ recording_id: 4, peak: 1 });
  assert.equal(p.meter(), '');
});

test('compact strokes follow the same quiet signal as the meter and forget silence and gaps', () => {
  const p = page();
  p.layout('compact');
  p.send({ state: 'recording', recording_id: 9, capturing: true });
  const sample = peak => p.level({ recording_id: 9, peak });
  assert.equal(p.bars(), '0.000');
  sample(0.0001); // Below the compact display range.
  assert.equal(p.bars(), '0.000');
  sample(0.001); // -60 dBFS
  assert.equal(p.bars(), '0.167');
  assert.equal(p.meter(), 'scaleX(0.167)');
  sample(0.1);
  assert.equal(p.bars(), '0.722');
  sample(0);
  assert.equal(p.bars(), '0.000');
  assert.equal(p.signal(), false);
  sample(0.1);
  assert.equal(p.bars(), '0.722');
  p.advance(150);
  assert.equal(p.bars(), '0.722');
  p.advance(1);
  assert.equal(p.bars(), '0.000');
  assert.equal(p.meter(), 'scaleX(0.000)');
  sample(0.1);
  p.send({ state: 'recording', recording_id: 10, capturing: true });
  sample(1);
  assert.equal(p.bars(), '0.000');
  assert.equal(p.signal(), false);
});

test('motion changes during capture stop and resume feedback without restarting the clock', () => {
  const p = page();
  p.reduce(true);
  p.send({ state: 'recording', recording_id: 6, capturing: true });
  p.level({ recording_id: 6, peak: 1 });
  assert.equal(p.animating(), false);
  assert.equal(p.meter(), '');
  assert.equal(p.edge(), 'recording');
  p.advance(2000);
  p.reduce(false);
  assert.equal(p.animating(), true);
  assert.equal(p.meter(), '');
  p.level({ recording_id: 6, peak: 1 });
  assert.equal(p.meter(), 'scaleX(1.000)');
  p.reduce(true);
  assert.equal(p.animating(), false);
  assert.equal(p.meter(), '');
  p.advance(1000);
  assert.equal(p.status(), '00:03');
  p.send({ state: 'idle', recording_id: 7 });
  p.reduce(false);
  assert.equal(p.animating(), false);
});

test('the outline turns red only while sound is taken, and follows the real state after', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 1, capturing: false, message: '準備中…' });
  assert.equal(p.edge(), undefined);
  assert.equal(p.capturing(), false);
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  assert.equal(p.edge(), 'recording');
  assert.equal(p.capturing(), true);
  p.advance(3000);
  assert.equal(p.edge(), 'recording');
  p.send({ state: 'working', recording_id: 1, capturing: false, message: '辨識中・再點一下取消' });
  assert.equal(p.edge(), 'working');
  assert.equal(p.capturing(), false);
  p.send({ state: 'done', recording_id: 1, waiting: false, message: '已輸入文字', text: '好' });
  assert.equal(p.edge(), undefined);
  p.send({ state: 'done', recording_id: 2, waiting: true, message: '無法確認已完整輸入，請先檢查欄位；不會自動重送', text: '好' });
  assert.equal(p.edge(), 'attention');
  p.send({ state: 'retry', recording_id: 3, message: '線上未回傳文字・點圖示改用本機辨識' });
  assert.equal(p.edge(), 'attention');
  p.send({ state: 'error', recording_id: 3, message: '找不到麥克風' });
  assert.equal(p.edge(), 'attention');
  p.send({ state: 'idle', recording_id: 3 });
  assert.equal(p.edge(), undefined);
});

test('an older round cannot bring back its colour or restart the timer', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 2, capturing: true });
  p.advance(4000);
  p.send({ state: 'error', recording_id: 1, message: '舊錯誤' });
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  assert.equal(p.edge(), 'recording');
  assert.equal(p.status(), '00:04');
});

// The whole page with a fake clock, to follow the alert and put-away timers across rounds. Every call to Rust
// is recorded; hide_capsule answers as Rust would (true unless a test says otherwise).
function wholePage() {
  const source = fs.readFileSync(path.join(__dirname, '../app.js'), 'utf8');
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) {
      const classes = new Set(), handlers = new Map();
      nodes.set(id, {
        id, textContent: '', value: '', title: '', hidden: true, dataset: {}, attributes: new Set(), children: [],
        childElementCount: 0, scrollTop: 0, scrollHeight: 0, clientHeight: 0, offsetWidth: 0,
        hasAttribute(name) { return this.attributes.has(name); },
        removeAttribute(name) { this.attributes.delete(name); },
        toggleAttribute(name, on) { if (on) this.attributes.add(name); else this.attributes.delete(name); },
        style: { setProperty(name, value) { this[name] = value; }, removeProperty(name) { delete this[name]; } },
        classList: { add: (...names) => names.forEach(n => classes.add(n)), remove: (...names) => names.forEach(n => classes.delete(n)), contains: n => classes.has(n) },
        querySelector: () => node('key'), querySelectorAll: () => [],
        setAttribute() {}, getAttribute() { return ''; },
        addEventListener(name, fn) { handlers.set(name, [...(handlers.get(name) || []), fn]); }, fire(name, event = {}) { (handlers.get(name) || []).forEach(fn => fn(event)); },
        replaceChildren() {}, appendChild() {}, insertBefore() {}, remove() {}, focus() {}, getBoundingClientRect() { return {}; },
      });
    }
    return nodes.get(id);
  };
  const listeners = new Map(), calls = [];
  let now = 0, timers = [], nextTimer = 1, hideAnswer = true;
  const answers = {
    facts: () => ({ layout: 'docked', side: { left: false, above: false }, state: 'idle', recording_id: 0, capturing: false, waiting: false,
      message: '', text: '', mode: '', platform: 'windows', streaming_preview: { version: 0, recording_id: null, sentences: [], pending: 0 } }),
    hide_capsule: () => hideAnswer,
    history_list: () => [],
  };
  const root = node('root');
  const context = vm.createContext({
    window: { __TAURI__: {
      core: { invoke(name, args) { calls.push({ name, args }); return Promise.resolve(answers[name]?.(args)); } },
      event: { listen(name, fn) { listeners.set(name, fn); return Promise.resolve(); } },
      window: { getCurrentWindow: () => ({ startDragging() {} }) },
    } },
    document: { querySelector: () => node('capsule'), getElementById: node, createElement: () => node('p'), documentElement: root,
      addEventListener() {}, hasFocus: () => false, activeElement: null, body: null },
    matchMedia: () => ({ matches: false }), getComputedStyle: () => ({ getPropertyValue: () => '', transform: '' }),
    performance: { now: () => now },
    setInterval: () => 0, clearInterval() {},
    setTimeout(fn, ms = 0) { const id = nextTimer++; timers.push({ id, at: now + ms, fn }); return id; },
    clearTimeout(id) { timers = timers.filter(timer => timer.id !== id); },
    requestAnimationFrame: () => 1, cancelAnimationFrame() {}, Option: function Option() {},
  });
  vm.runInContext(source, context);
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const capsule = node('capsule');
  const emit = async (name, payload) => { listeners.get(name)({ payload }); await settle(); };
  return {
    emit,
    async voice(value) { await emit('voice', { capturing: false, waiting: false, message: '', text: '', ...value }); },
    // Shows a problem as layout.rs does: the voice event first, then the alert with the shape.
    async problem(recording_id, state = 'retry') {
      await this.voice({ state, recording_id });
      await emit('alert', true);
      await emit('layout', 'compact');
    },
    async advance(ms) {
      const end = now + ms;
      for (;;) {
        await settle();
        const due = timers.filter(timer => timer.at <= end).sort((a, b) => a.at - b.at || a.id - b.id)[0];
        if (!due) break;
        timers = timers.filter(timer => timer !== due);
        now = due.at;
        due.fn();
        await settle();
      }
      now = end;
      await settle();
    },
    // Plain copies: the page's objects come from another realm.
    hides: () => JSON.parse(JSON.stringify(calls.filter(call => call.name === 'hide_capsule').map(call => call.args))),
    fading: () => capsule.classList.contains('fade-out'),
    pointer(inside) { root.fire(inside ? 'pointerenter' : 'pointerleave'); },
    click: id => node(id).fire('click', { preventDefault() {} }),
    answerHide(value) { hideAnswer = value; },
    bars() { vm.runInContext('follow()', context); return node('key').style['--level']; },
    meter: () => node('level').style.transform,
    settle,
  };
}

test('the pill redraws fresh editor input on its own scale without reviving silence or expired peaks', async () => {
  const p = wholePage();
  await p.settle();
  await p.emit('layout', 'editor');
  await p.voice({ state: 'recording', recording_id: 1, capturing: true });
  const level = peak => p.emit('level', { recording_id: 1, peak });
  await level(0.25);
  assert.equal(p.bars(), '0.500');
  await level(0);
  await p.emit('layout', 'compact');
  assert.equal(p.bars(), '0.000');
  assert.equal(p.meter(), 'scaleX(0.000)');
  await p.emit('layout', 'editor');
  await level(0.001);
  await p.advance(140);
  await p.emit('layout', 'compact');
  assert.equal(p.bars(), '0.167');
  assert.equal(p.meter(), 'scaleX(0.167)');
  await p.emit('layout', 'editor');
  await level(1);
  await p.advance(151);
  await p.emit('layout', 'compact');
  assert.equal(p.bars(), '0.000');
  assert.equal(p.meter(), 'scaleX(0.000)');
});

test('a retry alert goes after four seconds and names its own round and state', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(1);
  await p.advance(3999);
  assert.deepEqual(p.hides(), []);
  await p.advance(200);
  assert.deepEqual(p.hides(), [{ recordingId: 1, state: 'retry' }]);
});

test('an old alert timer cannot put away the next round, even when it also ends in a retry', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(1);
  await p.advance(3000);
  // Round 2 records, fails online again and shows its own retry before round 1's four seconds are up.
  await p.voice({ state: 'recording', recording_id: 2, capturing: true });
  await p.emit('alert', false);
  await p.voice({ state: 'working', recording_id: 2 });
  await p.problem(2);
  await p.advance(1500);
  assert.deepEqual(p.hides(), [], 'round 1 timer fired into round 2');
  await p.advance(3000);
  assert.deepEqual(p.hides(), [{ recordingId: 2, state: 'retry' }]);
});

test('an alert timer already fading stands down when a new alert or state arrives', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(1);
  await p.advance(4000);
  assert.ok(p.fading());
  // During the fade the same round moves from retry to an error, with its own alert.
  await p.problem(1, 'error');
  await p.advance(140);
  assert.deepEqual(p.hides(), []);
  assert.ok(!p.fading(), 'the new alert must stay in sight');
  await p.advance(4200);
  assert.deepEqual(p.hides(), [{ recordingId: 1, state: 'error' }]);
});

test('the pointer on the alert keeps it, and leaving starts the four seconds again', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(3);
  p.pointer(true);
  await p.advance(10000);
  assert.deepEqual(p.hides(), []);
  p.pointer(false);
  await p.advance(3900);
  assert.deepEqual(p.hides(), []);
  await p.advance(300);
  assert.deepEqual(p.hides(), [{ recordingId: 3, state: 'retry' }]);
});

test('an alert Rust refuses to put away stays in sight', async () => {
  const p = wholePage();
  await p.settle();
  p.answerHide(false);
  await p.problem(4);
  await p.advance(4200);
  assert.equal(p.hides().length, 1);
  assert.ok(!p.fading());
});

test('putting the text away after a copy names the round it was for and skips a newer one', async () => {
  const p = wholePage();
  await p.settle();
  await p.voice({ state: 'done', recording_id: 5, waiting: true, text: '甲' });
  await p.emit('layout', 'editor');
  p.click('collapse');
  await p.advance(300);
  assert.deepEqual(p.hides(), [{ recordingId: 5 }]);
  // A collapse whose fade is overtaken by a result from a newer round, without a recording in between,
  // such as a recognised file, does not put that result away.
  await p.voice({ state: 'done', recording_id: 6, waiting: true, text: '乙' });
  p.click('collapse');
  await p.advance(50);
  await p.voice({ state: 'done', recording_id: 7, waiting: true, text: '丙' });
  await p.advance(300);
  assert.deepEqual(p.hides(), [{ recordingId: 5 }]);
  assert.ok(!p.fading());
});
