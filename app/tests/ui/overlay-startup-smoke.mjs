// Run with Node 20+: node app/tests/ui/overlay-startup-smoke.mjs <Chrome or Edge executable>
// Production overlay markup and code; synthetic IPC only, no Tauri process, microphone or paste.
import { runDomSmoke } from './run-dom-smoke.mjs';

const preload = String.raw`
const calls = [];
const listeners = new Map();
let registerVoice, deliverFacts, finishCopy, historyItems = [];
function emit(type, payload) {
  const callback = listeners.get(type);
  if (!callback) throw Error('unregistered event: ' + type);
  callback({ payload });
}
window.__TAURI__ = {
  core: { async invoke(name) {
    calls.push(name);
    if (name === 'facts') return new Promise(resolve => { deliverFacts = resolve; });
    if (name === 'history_list') return structuredClone(historyItems);
    if (name === 'copy_preview') return new Promise(resolve => { finishCopy = resolve; });
    if (name === 'arrange' || name === 'hide_capsule') return;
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
    deliverFacts({ state: 'recording', message: 'stale', text: '', layout: 'bar', platform: 'windows',
      mode: '', shortcut: 'Ctrl+Alt+R', text_size: 20, appearance: 0, side: { left: false, above: false },
      streaming_preview: preview(2, 1, ['過期暫定稿']) });
    await turn();
    check(document.querySelector('.capsule').dataset.state === 'done', 'stale facts overtook the final voice event');
    check(document.querySelector('.capsule').dataset.layout === 'editor', 'stale facts closed the final editor');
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
    check(line === list.firstElementChild && list.textContent === '修正第二輪 β blocker', 'revision updates the same line');
    emit('voice-preview', preview(5, 2, ['重複版本不得覆寫']));
    emit('voice-preview', preview(2, 1, ['遲到的第一輪']));
    check(list.textContent === '修正第二輪 β blocker', 'duplicate or stale interim was accepted');
    emit('voice-preview', preview(6, null, []));
    emit('voice', voiceEvent('idle'));
    check(list.hidden && list.textContent === '' && document.getElementById('text').value === '', 'cancel clears interim and no final appears');
    check(calls.join(',') === 'facts,history_list', 'display events must not perform paste, clipboard, recording or writes');
    // An editor shrink waits for its card animation. Cancel and start another
    // round before it settles; no old width should be applied to the new bar.
    emit('layout', 'editor');
    emit('voice', voiceEvent('recording'));
    emit('shorten', 240);
    emit('voice', voiceEvent('idle'));
    emit('voice', voiceEvent('recording'));
    emit('layout', 'bar');
    await new Promise(resolve => setTimeout(resolve, CARD_MS + 15));
    check(!document.querySelector('.capsule').classList.contains('shortening'), 'old editor shrink overtook the new dictation');
    emit('voice', voiceEvent('idle'));

    // Channels can deliver the result before the editor shape. Never invent an outcome.
    emit('layout', 'compact');
    const show = (state, message, text = '') => emit('voice', { state, message, text });
    const current = () => document.getElementById('status').textContent;
    for (const [message, short] of [['已輸入', '已輸入'], ['已輸入文字', '已輸入'], ['已插入並複製文字', '已輸入並複製'],
      ['已插入・剪貼簿忙碌，結果可取回', '已輸入'], ['已複製文字・可手動貼上', '已複製'],
      ['辨識完成・可編輯後複製', '保留預覽'], ['剪貼簿忙碌・結果可取回', '保留預覽'],
      ['無法確認已完整輸入，請先檢查欄位；不會自動重送', '未確認輸入'], ['無法確認原欄位或游標，完整結果在預覽', '未確認輸入'],
      ['請點複製，再到草稿貼上', '請手動複製']]) {
      show('done', message, original);
      check(current() === short && byId('status').title === message && byId('announcement').textContent === message,
        'misstated terminal outcome in compact: ' + current());
    }
    show('sent', '已複製文字・可手動貼上', original);
    emit('alert', true);
    check(current() === '已複製' && byId('note').textContent === '已複製' && byId('note').checkVisibility(),
      'a result that was dealt with shows its short outcome in the panel under the mark');
    emit('alert', false);
    show('done', '', original);
    check(current() === '辨識完成', 'an unclassified result must not claim delivery');
    show('recording', '準備中…');
    check(current() === '準備中…', 'do not prompt speech before ready');
    show('recording', 'Claude 可以說話');
    check(current() === 'Claude 可以說話', 'ready cue lost');
    emit('voice', { state: 'recording', capturing: true, message: '錄音中，再按一次停止', text: '' });
    check(/^00:/.test(current()) && byId('announcement').textContent === '錄音中，再按一次停止', 'timer must not chatter into the live region');
    const before = mic.getBoundingClientRect();
    emit('voice-preview', preview(7, 3, ['合成字幕']));
    check(getComputedStyle(list).display === 'none' && mic.getBoundingClientRect().x === before.x, 'compact caption update changed geometry');
    emit('captions', true);
    check(getComputedStyle(list).display === 'block' && mic.getBoundingClientRect().x === before.x, 'captions must open inside the same outline');
    emit('captions', false);
    check(getComputedStyle(list).display === 'none', 'the next dictation starts slim');
    emit('alert', true);
    show('retry', '連線逾時・點圖示改用本機辨識');
    check(byId('again').checkVisibility() && !byId('cancel').checkVisibility() && !byId('settings').checkVisibility(),
      'a retry under the mark offers only its retry button');
    check(getComputedStyle(document.querySelector('.key-base')).display === 'none', 'the mark drops its keycap');
    emit('alert', false);
    show('working', '辨識中・可按「取消」');
    check(byId('note').textContent === '辨識中' && mic.getAttribute('aria-disabled') === 'true' &&
      byId('cancel').getAttribute('aria-label') === '取消辨識', 'working phase or accessible action lost');
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) {
      check(getComputedStyle(document.querySelector('.key-bar')).animationName === 'none', 'reduced motion still animates the key');
    }
    emit('layout', 'bar');
    check(getComputedStyle(list).display === 'block', 'caption layout must retain readable text');
    emit('voice-preview', preview(8, null, []));
    show('error', '麥克風沒有回應');
    check(current() === '麥克風沒有回應', 'missing actionable error');
    show('retry', '請點圖示改用本機辨識');
    check(mic.getAttribute('aria-label') === '改用本機辨識', 'retry control lost');
    show('done', '輸入位置已變更，結果保留在預覽', original);
    // This test is about WebView focus, not the foreground application on either OS.
    mic.focus();
    emit('layout', 'editor');
    check(document.activeElement === mic, 'automatic preview stole focus');
    emit('edit-requested', 'history');
    check(document.activeElement === byId('history'), 'explicit history should focus its selector');
    emit('layout', 'editor');
    check(document.activeElement === byId('history'), 'repeated layout moved the keyboard out of history');
    emit('layout', 'bar');
    emit('edit-requested', 'text');
    emit('layout', 'editor');
    check(document.activeElement === editor, 'explicit edit preceding layout failed');
    emit('layout', 'bar');
    byId('edit').click();
    emit('layout', 'editor');
    check(document.activeElement === editor, 'explicit edit button lost keyboard access');

    // The first round's clipboard IPC returns only after the second round started.
    byId('copy-all').click();
    check(typeof finishCopy === 'function', 'copy command not dispatched');
    show('working', '辨識中');
    show('recording', '錄音中');
    finishCopy(true);
    await new Promise(resolve => setTimeout(resolve, 710));
    check(!calls.includes('hide_capsule'), 'late clipboard completion hid the new round');
    check(!calls.some(name => ['toggle_recording','set_preview','discard_result'].includes(name)), 'presentation performed an unsolicited write');
    emit('voice', voiceEvent('idle'));
    output.textContent = 'PASS ' + passes;
  } catch (error) { output.textContent = 'FAIL ' + error.message; }
})();
`;
runDomSmoke('index.html', 'Voice overlay', preload, verify);

const verifyReopen = String.raw`
(async () => {
  const output = document.querySelector('#smoke');
  const turn = () => new Promise(resolve => setTimeout(resolve, 10));
  try {
    await turn(); registerVoice(); await turn();
    deliverFacts({ state: 'done', message: '結果保留在預覽', text: '合成稿', layout: 'editor',
      platform: 'windows', mode: '', shortcut: 'Ctrl+Alt+R', text_size: 20, appearance: 0,
      side: { left: false, above: false }, streaming_preview: { version: 1, recording_id: null, sentences: [] } });
    await turn(); byId('copy-all').click(); finishCopy(true); await turn();
    historyItems = [{ at: 1, inserted: false, text: '最新合成稿' }];
    emit('edit-requested', 'history');
    await new Promise(resolve => setTimeout(resolve, 710));
    if (calls.includes('hide_capsule') || document.activeElement !== byId('history')) {
      throw Error('an older copy hid explicitly reopened history');
    }
    if (![...byId('history').options].some(item => item.textContent.includes('最新合成稿'))) {
      throw Error('explicit history re-open did not refresh the indexed choices');
    }
    output.textContent = 'PASS 2';
  } catch (error) { output.textContent = 'FAIL ' + error.message; }
})();
`;
runDomSmoke('index.html', 'Explicit history after copy', preload, verifyReopen);
