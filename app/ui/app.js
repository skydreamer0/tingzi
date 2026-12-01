// The window only shows state; recording, recognition and insertion all happen in the Rust side.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const capsule = document.querySelector('.capsule');
const byId = id => document.getElementById(id);
const mic = byId('mic'), status = byId('status'), detail = byId('detail'), level = byId('level'), editor = byId('text');
const micLabels = { recording: '停止錄音', working: '取消辨識', retry: '改用本機辨識' };
const streamingPreview = byId('streaming-preview');
let previewVersion = -1;

let previewRecording = null, shownSentences = [];
const pendingLine = document.createElement('p');
pendingLine.className = 'pending';

function receiveStreamingPreview(preview) {
  if (preview.version <= previewVersion) return;
  previewVersion = preview.version;
  const { recording_id, sentences } = preview;
  const newRecording = recording_id !== previewRecording;
  const followTail = newRecording || streamingPreview.hidden ||
    streamingPreview.scrollHeight - streamingPreview.scrollTop - streamingPreview.clientHeight <= 2;
  if (newRecording) {
    streamingPreview.replaceChildren();
    shownSentences = [];
    previewRecording = recording_id;
  }
  capsule.toggleAttribute('data-streaming', recording_id != null);
  // Preserve stable lines (including a screen reader's current line). A
  // revision only replaces text in its own line; none of this types text.
  for (let i = sentences.length; i < shownSentences.length; i++) {
    streamingPreview.children[sentences.length].remove();
  }
  for (let i = 0; i < sentences.length; i++) {
    if (sentences[i] === shownSentences[i]) continue;
    let line = streamingPreview.children[i];
    if (!line || line === pendingLine) {
      line = document.createElement('p');
      streamingPreview.insertBefore(line, pendingLine.parentNode ? pendingLine : null);
    }
    line.textContent = sentences[i];
  }
  shownSentences = sentences;
  if (preview.fallback || preview.pending > 0) {
    const message = preview.fallback ? '停止錄音後會辨識還沒出字的部分' : '辨識中…';
    if (pendingLine.textContent !== message) pendingLine.textContent = message;
    if (!pendingLine.parentNode) streamingPreview.appendChild(pendingLine);
  } else {
    pendingLine.remove();
  }
  streamingPreview.hidden = !streamingPreview.childElementCount;
  if (followTail && !streamingPreview.hidden) streamingPreview.scrollTop = streamingPreview.scrollHeight;
}

let voice = { state: 'idle', message: '', text: '' };
let idleText = '點圖示開始錄音';
// What the Zhuyin input method is typing, once it has said so.
let mode = '';
let recordingSince = 0, clock = 0, noticeTimer = 0;
// Set when this recording uses the default microphone because the chosen one could not be used.
let substitute = '';
const key = mic.querySelector('.key');
const still = matchMedia('(prefers-reduced-motion: reduce)');
// Animation times from tokens.css; the numbers after them only stand in if the sheet failed to load.
const motion = (name, fallback) => parseFloat(getComputedStyle(document.documentElement).getPropertyValue(`--motion-${name}`)) || fallback;
const CARD_MS = motion('fast', 140), PILL_MS = motion('base', 200);
// Latest microphone level (square-rooted) and what the bars currently show.
let heard = 0, shown = 0, frame = 0, tapTimer = 0;

// Fast attack, slower release, so the bars fall back instead of flickering.
function follow() {
  shown = Math.max(heard, shown * 0.85);
  key.style.setProperty('--level', shown.toFixed(3));
  frame = requestAnimationFrame(follow);
}

function startBars() {
  heard = shown = 0;
  if (!still.matches && !frame) frame = requestAnimationFrame(follow);
}

function stopBars() {
  cancelAnimationFrame(frame);
  frame = 0;
  key.style.removeProperty('--level');
}

// The keycap dips once, as if the key had been pressed.
function tap() {
  if (still.matches) return;
  clearTimeout(tapTimer);
  mic.classList.add('tap');
  tapTimer = setTimeout(() => mic.classList.remove('tap'), CARD_MS);
}

function elapsed() {
  const seconds = Math.floor((Date.now() - recordingSince) / 1000);
  return `錄音中 ${String(Math.floor(seconds / 60)).padStart(2, '0')}:${String(seconds % 60).padStart(2, '0')}`;
}

function render() {
  const { state, message, text } = voice;
  capsule.dataset.state = state;
  // With a result, the text is the main line and what happened to it sits above in small type.
  // The open editor already shows the text, so the bar then says only what happened.
  const textInBar = state === 'done' && capsule.dataset.layout !== 'editor';
  // The pill is short while dictating, so "click again to cancel" moves to the tooltip.
  const said = state === 'working' ? message.split('・')[0] : message;
  status.textContent = textInBar ? text : state === 'recording' ? elapsed() : said || idleText;
  status.title = textInBar ? text : state === 'recording' && substitute ? `${substitute}。${message}` : state === 'recording' || state === 'working' ? message : '';
  detail.textContent = textInBar ? message : state === 'recording' ? substitute : state === 'idle' && mode ? `注音輸入法：${mode}` : '';
  detail.title = state === 'recording' ? substitute : '';
  mic.setAttribute('aria-pressed', String(state === 'recording'));
  mic.setAttribute('aria-label', micLabels[state] || '開始錄音');
  mic.title = mic.getAttribute('aria-label');
  if (state !== 'recording') level.style.transform = '';
}

const dictating = state => state === 'recording' || state === 'working';
const bars = [...key.querySelectorAll('.key-bar')];

let lastVoiceEvent = -1;
function receive(next, snapshot = false) {
  // A snapshot never outranks the live event with the same revision.
  if (!snapshot && next.revision != null) {
    if (next.revision <= lastVoiceEvent) return;
    lastVoiceEvent = next.revision;
  }
  const was = voice.state;
  // Recognition is over: the bars ease back from wherever the wave left them, rather than jump.
  const held = was === 'working' && next.state !== 'working' && !still.matches ? bars.map(bar => getComputedStyle(bar).transform) : null;
  if (next.state === 'recording' && was !== 'recording') {
    recordingSince = Date.now();
    clock = setInterval(render, 500);
    startBars();
    tap();
  } else if (next.state !== 'recording') {
    clearInterval(clock);
    substitute = '';
    if (was === 'recording') { stopBars(); tap(); }
    else if (next.state === 'done' && was !== 'done') tap();
  }
  if (next.state !== 'done') stopSettling();
  // Invalidate pending dismissal even for a second result without an intervening recording
  // (e.g. opening a history item). Recording → working is the same native shrink.
  if (!(dictating(was) && next.state === 'working') &&
      (next.state !== was || next.text !== voice.text || next.message !== voice.message)) {
    abandonFold();
    stopSettling();
    editedDraft = false;
  }
  // A dictation that ends before its pill has shortened gives the pill back whole.
  if (!dictating(next.state)) capsule.classList.remove('shortening');
  voice = next;
  if (editor.value !== next.text) editor.value = next.text;
  render();
  if (held) {
    bars.forEach((bar, index) => { bar.style.transform = held[index]; });
    void key.getBoundingClientRect();
    requestAnimationFrame(() => bars.forEach(bar => bar.style.removeProperty('transform')));
  }
}

// A short confirmation, such as "copied", that gives the line back afterwards.
function notice(text) {
  clearTimeout(noticeTimer);
  (detail.textContent ? detail : status).textContent = text;
  noticeTimer = setTimeout(render, 2000);
}

// Recent dictations, newest first; choosing one brings its text back into the editor. A refined dictation is
// followed by the text as it was before refinement, so the two can be compared.
const recent = byId('history');
const shortened = (text) => (text.length > 18 ? text.slice(0, 18) + '…' : text);
async function loadRecent() {
  const items = await invoke('history_list');
  recent.replaceChildren(new Option('最近紀錄…', ''), ...items.flatMap((item, index) => {
    const time = new Date(item.at * 1000).toLocaleTimeString('zh-TW', { hour: '2-digit', minute: '2-digit', hour12: false });
    const options = [new Option(`${time}${item.inserted ? '' : '（未貼上）'} ${shortened(item.text)}`, String(index))];
    if (item.before) options.push(new Option(`　└ 潤稿前 ${shortened(item.before)}`, `${index}:before`));
    return options;
  }));
}
recent.addEventListener('change', () => {
  if (recent.value !== '') {
    abandonFold();
    stopSettling();
    const [index, which] = recent.value.split(':');
    invoke('history_use', { index: Number(index), before: which === 'before' });
  }
  recent.value = '';
});

// Which edge the keycap is on, and whether the editor card opens above the pill.
function setSide(side) {
  capsule.dataset.side = side.left ? 'left' : 'right';
  capsule.dataset.above = String(side.above);
}

// Everything folds back the way it came: the card into the pill, then the pill into the keycap.
// The window only shrinks once the fold has played. Both times come from tokens.css, which style.css
// animates with too; layout.rs checks that its own copy of the pill's time matches.
const wait = ms => new Promise(done => setTimeout(done, ms));
const timers = { grow: 0, card: 0 };
// Counts the put-aways asked for; a newer one, a new dictation or typing makes an older one stand down.
let round = 0;
function abandonFold() {
  capsule.classList.remove('closing', 'card-closing');
  return ++round;
}

// Plays the fold from the current shape towards `to`; resolves when the window may shrink.
async function fold(to, mine = round) {
  const from = capsule.dataset.layout;
  if (still.matches || from === to || from === 'docked') return;
  capsule.classList.remove('opening', 'card-opening');
  if (from === 'editor') {
    capsule.classList.add('card-closing');
    await wait(CARD_MS);
    if (mine !== round) return;
  }
  if (to === 'docked') {
    capsule.style.setProperty('--shown', '72px');
    capsule.classList.add('closing');
    await wait(PILL_MS);
  }
}

// A dictation started with the pill or the editor open: the card rolls up into the pill, then the pill's far end
// folds back to `width`, the short pill's length. The Rust side shrinks the window once both have played.
async function shorten(width) {
  if (still.matches) return;
  const mine = round;
  capsule.classList.remove('opening', 'card-opening');
  if (capsule.dataset.layout === 'editor') {
    capsule.classList.add('card-closing');
    await wait(CARD_MS);
    if (mine !== round || !dictating(voice.state)) return;
  }
  capsule.style.setProperty('--shown', `${width}px`);
  capsule.classList.add('shortening');
}

// Folds the window back to `to`, after `delay` so a confirmation such as "copied" can be read.
async function putAway(to, delay = 0, mine = abandonFold()) {
  stopSettling();
  if (delay) await wait(delay);
  if (mine !== round || capsule.dataset.layout === to) return;
  await fold(to, mine);
  if (mine === round) invoke('arrange', { shape: to, revision: voice.revision });
}

// Back to the keycap or the pill, whichever the user had before the dictation opened the window.
async function goHome(delay = 0, mine = abandonFold()) {
  stopSettling();
  const to = await invoke('home');
  if (mine === round) await putAway(to, delay, mine);
}

// The window has already grown when this runs, so the pill is clipped back to its old width and opens from there.
let width = innerWidth;
addEventListener('resize', () => {
  const from = width;
  width = innerWidth;
  // The window has shrunk to the folded pill, which now fills it.
  if (innerWidth < from) capsule.classList.remove('shortening');
  if (innerWidth <= from || still.matches) return;
  capsule.classList.remove('closing', 'card-closing', 'opening', 'shortening');
  capsule.style.setProperty('--shown', `${from}px`);
  void capsule.offsetWidth;
  capsule.classList.add('opening');
  clearTimeout(timers.grow);
  timers.grow = setTimeout(() => capsule.classList.remove('opening'), PILL_MS + 60);
});

function setLayout(shape) {
  const was = capsule.dataset.layout;
  capsule.classList.remove('closing', 'card-closing');
  // The card unrolls out of the pill, downwards or upwards, as it folds back in.
  if (shape === 'editor' && was !== 'editor' && !still.matches) {
    capsule.classList.add('card-opening');
    clearTimeout(timers.card);
    timers.card = setTimeout(() => capsule.classList.remove('card-opening'), PILL_MS + 60);
  }
  capsule.dataset.layout = shape;
  if (shape === 'bar' && was !== 'bar') streamingPreview.scrollTop = streamingPreview.scrollHeight;
  render();
  if (shape === 'editor') { loadRecent(); editor.focus(); }
}

// When the preview opened over text that was already inserted, it folds back by itself once the user has
// left it alone for a while. Using the window (pointing, typing, scrolling, the recent list) starts the
// wait again; the Rust side says how long it is, and only for text that was inserted.
let settleMs = 0, settleTimer = 0, pointerInside = false, composing = false, editedDraft = false;
function settleLater() {
  clearTimeout(settleTimer);
  if (settleMs) settleTimer = setTimeout(settle, settleMs);
}
function settle() {
  if (!settleMs || voice.state !== 'done' || capsule.dataset.layout !== 'editor') return stopSettling();
  // Still being read or chosen from: wait another round.
  if (pointerInside || composing || document.activeElement === recent) return settleLater();
  goHome();
}
function stopSettling() {
  clearTimeout(settleTimer);
  settleMs = 0;
}
for (const type of ['pointerdown', 'pointermove', 'keydown', 'wheel', 'input', 'change']) {
  document.addEventListener(type, () => { if (settleMs) settleLater(); }, { capture: true, passive: true });
}
document.documentElement.addEventListener('pointerenter', () => { pointerInside = true; });
document.documentElement.addEventListener('pointerleave', () => { pointerInside = false; if (settleMs) settleLater(); });

// Copying is usually the last thing done with the text, so the window then folds back by itself.
async function copyAndPutAway() {
  const mine = abandonFold();
  if (await invoke('copy_preview') && mine === round) goHome(700, mine);
}

// Dragging the button moves the window; a press that stays put is a click.
const appWindow = window.__TAURI__.window.getCurrentWindow();
let pressAt = null, dragged = false;
mic.addEventListener('pointerdown', event => {
  if (event.button !== 0) return;
  pressAt = { x: event.screenX, y: event.screenY };
  dragged = false;
});
mic.addEventListener('pointermove', event => {
  if (!pressAt || dragged || !(event.buttons & 1)) return;
  if (Math.hypot(event.screenX - pressAt.x, event.screenY - pressAt.y) < 5) return;
  dragged = true;
  pressAt = null;
  appWindow.startDragging();
});
mic.addEventListener('pointerup', () => { pressAt = null; });
mic.addEventListener('click', event => {
  if (dragged) { dragged = false; event.preventDefault(); return; }
  invoke('toggle_recording');
});
// The docked button has no others beside it, so a right-click opens the full bar.
mic.addEventListener('contextmenu', event => { event.preventDefault(); invoke('arrange', { shape: 'bar' }); });
byId('copy').addEventListener('click', copyAndPutAway);
byId('copy-all').addEventListener('click', copyAndPutAway);
byId('edit').addEventListener('click', () => { abandonFold(); invoke('arrange', { shape: 'editor' }); });
byId('collapse').addEventListener('click', () => goHome());
byId('dock').addEventListener('click', () => putAway('docked'));
byId('discard').addEventListener('click', () => invoke('discard_result'));
byId('convert').addEventListener('click', () => invoke('convert_clipboard_script'));
byId('settings').addEventListener('click', () => invoke('open_settings'));
editor.addEventListener('compositionstart', () => {
  composing = true;
  abandonFold();
});
editor.addEventListener('compositionend', () => { composing = false; settleLater(); });
editor.addEventListener('input', () => {
  abandonFold();
  // The edited draft is not the text previously inserted in the target app.
  editedDraft = true;
  stopSettling();
  voice.text = editor.value;
  invoke('set_preview', { text: editor.value, revision: voice.revision });
});
document.addEventListener('keydown', event => {
  // Escape first belongs to an active IME composition, not the surrounding editor.
  if (event.key === 'Escape' && !composing && !event.isComposing && event.keyCode !== 229 && capsule.dataset.layout === 'editor') goHome();
});

listen('settle', event => {
  if (editedDraft || voice.state !== 'done') return;
  settleMs = Number(event.payload) * 1000;
  settleLater();
});
listen('preview-paste-feedback', ({ payload: [revision, message] }) => {
  if (revision === voice.revision && voice.state === 'done' && !editedDraft && !composing) notice(message);
});
listen('notice', event => notice(event.payload));
listen('microphone', event => { substitute = event.payload; render(); });
listen('closing', () => {
  // Rust only auto-folds a borrowed result/idle bar. An already queued event may
  // arrive after a recording opens it again; don't leave that bar visually shut.
  if ((voice.state === 'done' || voice.state === 'idle') && capsule.dataset.layout === 'bar') fold('docked');
});
listen('shorten', event => shorten(Number(event.payload)));
// Square root keeps quiet speech visible on the meter.
listen('level', event => {
  heard = Math.sqrt(Math.min(1, Math.max(0, Number(event.payload) || 0)));
  level.style.transform = `scaleX(${heard.toFixed(3)})`;
});

function applyLook(look) {
  const root = document.documentElement;
  if (look.appearance === 1) root.dataset.theme = 'light';
  else if (look.appearance === 2) root.dataset.theme = 'dark';
  else delete root.dataset.theme;
  for (const [name, value] of [['--accent', look.accent?.[0]], ['--on-accent', look.accent?.[1]]]) {
    if (value) root.style.setProperty(name, value); else root.style.removeProperty(name);
  }
  root.style.setProperty('--preview-size', look.text_size + 'px');
  idleText = look.shortcut === '停用' ? '點圖示開始錄音' : `按 ${look.shortcut} 或點圖示開始錄音`;
  render();
}

// Listen before requesting the startup snapshot. A late reply can only fill fields
// whose value did not already arrive in a live event.
const liveFields = new Set();
const initialListener = (name, apply) => listen(name, ({ payload }) => {
  liveFields.add(name);
  apply(payload);
});
const setMode = next => { mode = next; render(); };
Promise.all([
  initialListener('voice', receive),
  initialListener('layout', setLayout),
  initialListener('side', setSide),
  initialListener('look', applyLook),
  initialListener('mode', setMode),
  listen('voice-preview', ({ payload }) => receiveStreamingPreview(payload)),
]).then(() => invoke('facts')).then(facts => {
  if (facts.platform === 'macos') document.getElementById('paste-last-hint').textContent = 'Option+Shift+Z 再貼上一則';
  if (!liveFields.has('mode')) setMode(facts.mode);
  if (!liveFields.has('look')) applyLook(facts);
  if (!liveFields.has('side')) setSide(facts.side);
  if (!liveFields.has('layout')) setLayout(facts.layout);
  if (!liveFields.has('voice')) receive({ revision: facts.revision, state: facts.state, message: facts.message, text: facts.text }, true);
  receiveStreamingPreview(facts.streaming_preview); // Preview versions already reject stale snapshots.
});
