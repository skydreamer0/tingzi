// Run with Node 20+: node app/qa/overlay-startup-smoke.mjs <Chrome or Edge executable>
// Production overlay markup and code; synthetic IPC only, no Tauri process, microphone or paste.
import { runDomSmoke } from './run-dom-smoke.mjs';

const preload = String.raw`
const calls = [];
const listeners = new Map();
let registerVoice, deliverFacts;
function emit(type, payload) {
  const callback = listeners.get(type);
  if (!callback) throw Error('unregistered event: ' + type);
  callback({ payload });
}
window.__TAURI__ = {
  core: { async invoke(name) {
    calls.push(name);
    if (name === 'facts') return new Promise(resolve => { deliverFacts = resolve; });
    if (name === 'history_list') return [];
    throw Error('unexpected IPC: ' + name);
  }},
  event: { async listen(type, callback) {
    if (type === 'voice') await new Promise(resolve => { registerVoice = resolve; });
    listeners.set(type, callback);
  }},
  window: { getCurrentWindow: () => ({ startDragging: () => { throw Error('unexpected drag'); } }) },
};
`;

const verify = String.raw`
(async () => {
  const output = document.querySelector('#smoke');
  let passes = 0;
  const check = (ok, message) => { if (!ok) throw Error(message); ++passes; };
  const turn = () => new Promise(resolve => setTimeout(resolve, 10));
  const preview = (version, recording_id, sentences) => ({ version, recording_id, sentences, pending: 0, fallback: false });
  const voiceEvent = (state, text = '') => ({ state, text, message: '' });
  try {
    await turn();
    const requestedBeforeVoice = calls.includes('facts');
    registerVoice();
    await turn();
    check(typeof deliverFacts === 'function', 'the startup snapshot should be requested');
    const original = '完整繁中 ECG🙂。\n第二列。';
    // The Rust-side result and layout have already changed by the time the earlier snapshot returns.
    emit('voice-preview', preview(3, null, []));
    emit('voice', voiceEvent('done', original));
    emit('layout', 'editor');
    emit('side', { left: true, above: true });
    emit('mode', '全形');
    deliverFacts({ state: 'recording', message: 'stale', text: '', layout: 'bar', platform: 'windows',
      mode: '', shortcut: 'Ctrl+Alt+R', text_size: 20, appearance: 0, side: { left: false, above: false },
      streaming_preview: preview(2, 1, ['過期暫定稿']) });
    await turn();
    check(document.querySelector('.capsule').dataset.state === 'done', 'stale facts overtook the final voice event');
    check(document.querySelector('.capsule').dataset.layout === 'editor', 'stale facts closed the final editor');
    check(document.querySelector('.capsule').dataset.side === 'left' && document.querySelector('.capsule').dataset.above === 'true', 'stale facts replaced the newest placement direction');
    check(document.getElementById('text').value === original, 'the complete final text must remain in the editor');
    check(!requestedBeforeVoice, 'must register voice before asking for facts');
    check(document.getElementById('streaming-preview').hidden, 'stale snapshot must not bring partial text back after finalization');
    check(document.documentElement.style.getPropertyValue('--preview-size') === '20px', 'an unchanged field still hydrates from facts');

    emit('voice', voiceEvent('recording'));
    emit('layout', 'bar');
    emit('voice-preview', preview(4, 2, ['新的一輪 β blocker']));
    const list = document.getElementById('streaming-preview');
    const line = list.firstElementChild;
    check(!list.hidden && line.textContent === '新的一輪 β blocker', 'first interim should be visible');
    emit('voice-preview', preview(5, 2, ['修正第二輪 β blocker']));
    check(list.textContent === '修正第二輪 β blocker', 'latest revision is shown');
    emit('voice-preview', preview(5, 2, ['重複版本不得覆寫']));
    emit('voice-preview', preview(2, 1, ['遲到的第一輪']));
    check(list.textContent === '修正第二輪 β blocker', 'duplicate or stale interim was accepted');
    emit('voice-preview', preview(6, null, []));
    emit('voice', voiceEvent('idle'));
    check(list.hidden && list.textContent === '' && document.getElementById('text').value === '', 'cancel clears interim and no final appears');
    check(document.getElementById('detail').textContent === '注音輸入法：全形', 'stale facts replaced the newest input mode');
    check(calls.join(',') === 'facts,history_list', 'display events must not perform paste, clipboard, recording or writes');
    output.textContent = 'PASS ' + passes;
  } catch (error) { output.textContent = 'FAIL ' + error.message; }
})();
`;
runDomSmoke('index.html', 'Voice overlay', preload, verify);
