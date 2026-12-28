// Node 20+: node app/tests/ui/settings-navigation-smoke.mjs <Chromium executable>
// Real settings document in narrow CSS viewports. Local fixture IPC, never a native IME/service.
import { runDomSmoke } from './run-dom-smoke.mjs';

function preload(platform) {
  return `
    const platform = ${JSON.stringify(platform)};
    window.__TAURI__ = {
      core: { async invoke(name) {
        switch (name) {
          case 'load_settings': return {
            platform, prefs: { Engine:'local', Hotkey:{ Modifiers:3, Key:82 }, TextSize:20 },
            zhuyin: { layout:0, staged:false, candidate_size:24, line_size:44 },
            microphones:[], has_learning:platform === 'windows', has_word_list:true,
            has_keyboard:platform === 'windows', shortcut_bound:true, look:{appearance:0},
            modifier_keys:['Ctrl', 'Alt', 'Shift', 'Win'], claude_product_available:false
          };
          case 'local_state': return {ready:true, updates:[{title:'測試辨識器', from:'1', to:'2'}], files:[], models:[]};
          case 'update_state': return {current:'test-fixture'};
          case 'take_welcome': case 'take_report': return false;
          case 'learning_state': return true;
          case 'words_load': return [{word:'山泉',reading:'a-b'}, {word:'海浪',reading:'c-d'}];
          case 'replacements_load': return [{heard:'a',wanted:'A'}, {heard:'b',wanted:'B'}];
          case 'learned_words': return [{text:'山泉',reading:'a-b',hits:2}];
          case 'voice_learned': return [{word:'海浪',reading:'c-d'}];
          default: throw Error('Unexpected fixture call: ' + name);
        }
      } },
      event: { async listen() {} }
    };
  `;
}

const verify = String.raw`
(async () => {
  const output = document.querySelector('#smoke');
  let passes = 0;
  const check = (ok, why) => { if (!ok) throw Error(why); ++passes; };
  try {
    // Reuse the source page, fixture bridge and production script in an actual
    // nested browsing context so media queries and container geometry match.
    const copy = document.documentElement.cloneNode(true);
    copy.querySelector('#smoke').nextElementSibling.remove();
    copy.querySelector('#smoke').remove();
    const frame = document.createElement('iframe');
    Object.assign(frame.style, {position:'fixed', inset:'0', border:'0', width:'320px', height:'460px'});
    const ready = new Promise(resolve => frame.addEventListener('load', resolve, {once:true}));
    frame.srcdoc = '<!doctype html>' + copy.outerHTML;
    document.body.append(frame);
    await ready;
    const doc = frame.contentDocument, win = frame.contentWindow;
    const el = id => doc.getElementById(id);
    const turn = () => new Promise(resolve => setTimeout(resolve, 0));
    const press = (node, key) => node.dispatchEvent(new win.KeyboardEvent('keydown', {key, bubbles:true, cancelable:true}));
    const pages = doc.querySelector('.pages');
    check(el('update-note').textContent.includes('test-fixture') && el('local-update-note').textContent.includes('測試辨識器'), 'product update and recogniser update overwritten');
    check(new Set([...doc.querySelectorAll('[id]')].map(n => n.id)).size === doc.querySelectorAll('[id]').length, 'duplicate IDs');
    for (const id of ['voice', 'general', 'zhuyin', 'privacy', 'about']) {
      const tab = el('tab-' + id);
      if (id !== 'voice') press(doc.querySelector('[aria-selected="true"][role="tab"]'), 'ArrowDown');
      check(tab.tabIndex === 0 && !el('page-' + id).hidden, id + ' keyboard tab');
      check(pages.scrollWidth <= pages.clientWidth + 1, id + ' overflows at 320 CSS px');
    }
    el('tab-voice').click();
    check(!el('refine-settings').open && !el('audio-settings').open, 'advanced options exposed by default');
    el('refine-settings').querySelector('summary').click();
    check(el('refine-url').getBoundingClientRect().width > 0 && pages.scrollWidth <= pages.clientWidth + 1, 'advanced fields not accessible');
    const mac = platform === 'macos';
    check(el('tab-zhuyin').textContent.trim() === (mac ? '自訂詞' : '注音') && el('learn-fixes').closest('.row').hidden === mac, 'Windows-only learning on macOS');
    async function picker(opener, dialog, list, last) {
      const button = el(opener); button.focus(); button.click(); await turn();
      const menu = el(list);
      check(el(dialog).open && el(dialog).scrollWidth <= el(dialog).clientWidth + 1, dialog + ' modal opened and fits');
      menu.focus(); press(menu, 'End'); const selected = menu.querySelector('[aria-selected="true"]');
      check(selected?.textContent.includes(last) && selected.id === menu.getAttribute('aria-activedescendant'), list + ' End selects and announces an option');
      press(menu, 'Home'); check(menu.firstElementChild.getAttribute('aria-selected') === 'true', list + ' Home');
      el(dialog + '-close').click(); check(doc.activeElement === button, dialog + ' focus not restored');
    }
    await picker('manage-voice-words', 'words', 'words-list', '海浪');
    check(!mac || !el('words-intro').textContent.includes('打注音'), 'Mac promised an IME');
    await picker('manage-replacements', 'replacements', 'replacements-list', 'B');
    if (!mac) await picker('show-voice-learned', 'voice-learned', 'voice-learned-list', '海浪');
    el('tab-zhuyin').click();
    await picker('manage-words', 'words', 'words-list', '海浪');
    if (!mac) await picker('show-learned', 'learned', 'learned-list', '山泉');
    output.textContent = 'PASS ' + passes;
  } catch (reason) { output.textContent = 'FAIL ' + String(reason); }
})();
`;

for (const platform of ['windows', 'macos']) {
  runDomSmoke('settings.html', 'Settings navigation (' + platform + ')', preload(platform), verify);
}
