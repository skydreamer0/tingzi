const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

function page() {
  const source = fs.readFileSync(path.join(__dirname, '../app.js'), 'utf8');
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) nodes.set(id, {
      textContent: '', value: '', hidden: true, dataset: {},
      style: { setProperty(name, value) { this[name] = value; }, removeProperty(name) { delete this[name]; } },
      classList: { add() {}, remove() {} },
      querySelector: () => node('key'), querySelectorAll: () => [],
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
    matchMedia: () => ({ matches: true }), getComputedStyle: () => ({ getPropertyValue: () => '' }),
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
    advance(ms) { now += ms; intervals.forEach(fn => fn()); },
    status: () => node('status').textContent,
    meter: () => node('level').style.transform,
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
  assert.equal(p.status(), '錄音中 00:02');
  p.send({ state: 'recording', recording_id: 1, capturing: true, message: '可以說話' });
  p.advance(1000);
  assert.equal(p.status(), '錄音中 00:03');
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
  assert.equal(p.status(), '錄音中 00:01');
});
