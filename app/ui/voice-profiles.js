/* UI-only controls. Rust validates and stores the category and preset records. */
(() => {
  'use strict';
  const make = (tag, text = '') => {
    const node = document.createElement(tag);
    node.textContent = text;
    return node;
  };
  const option = (value, text) => Object.assign(make('option', text), { value });
  const field = (name, node) => {
    const label = make('label', name + ' ');
    label.append(node);
    return label;
  };
  const button = (name, action) => {
    const node = Object.assign(make('button', name), { type: 'button', className: 'button' });
    node.addEventListener('click', action);
    return node;
  };
  const note = text => {
    const node = make('p', text);
    node.className = 'note';
    node.setAttribute('role', 'status');
    return node;
  };
  const container = (...children) => {
    const node = make('div');
    node.className = 'group';
    node.append(...children);
    return node;
  };
  const profileId = (prefix, all) => {
    let n = 0;
    const stamp = Date.now().toString(36);
    while (all.some(item => item.Id === prefix + '-' + stamp + '-' + n)) n += 1;
    return prefix + '-' + stamp + '-' + n;
  };

  function mountWordCategories(root, { invoke, onSaved = () => {} }) {
    let data = null, words = [], pending = false, dirty = false, generation = 0;
    let checks = new Set(), groupChecks = new Set();
    const key = entry => JSON.stringify([entry.reading, entry.word]);

    const details = make('details');
    const controls = make('fieldset');
    controls.className = 'voice-profile-controls';
    const feedback = note('');
    controls.append(make('legend', '語音熱詞'));
    const filter = Object.assign(make('input'), { type: 'search' });
    const sort = make('select');
    sort.append(option('legacy', '原詞表順序'), option('name', '字詞'), option('group', '分類順序'));
    const scope = make('select');
    const target = make('select');
    const groupName = Object.assign(make('input'), { type: 'text', maxLength: 64 });
    const groups = make('div');
    const list = make('div');
    list.className = 'voice-profile-results';
    // The existing words dialog remains the scroll container. Limit the
    // rendered checkboxes; a search narrows a much larger legacy list.
    const assign = button('移到分類', () => {
      if (!checks.size) { feedback.textContent = '先勾選要移動的詞。'; return; }
      const group = data.Categories.find(item => item.Id === target.value);
      const entries = new Map(visibleEntries().map(entry => [key(entry), entry]));
      data.Categories.forEach(item => { item.Entries = item.Entries.filter(entry => !checks.has(key(entry))); });
      if (group) for (const id of checks) if (entries.has(id)) group.Entries.push(entries.get(id));
      checks.clear();
      mark();
      draw();
    });
    const activate = enabled => {
      if (!groupChecks.size) { feedback.textContent = '先勾選要變更的分類。'; return; }
      data.Categories.forEach(group => { if (groupChecks.has(group.Id)) group.Enabled = enabled; });
      mark();
      drawGroups();
    };
    const changeFilter = () => {
      checks.clear(); // A batch must never include a word the filter just hid.
      drawWords();
    };
    const add = button('新增分類', () => renameOrAdd(false));
    const rename = button('重新命名', () => renameOrAdd(true));
    function renameOrAdd(edit) {
      const Name = groupName.value.trim();
      const existing = edit && data.Categories.find(item => item.Id === target.value);
      if (edit && !existing) { feedback.textContent = '先在「搬移到」選擇分類。'; return; }
      if (!Name || data.Categories.some(group => group !== existing && group.Name.toLowerCase() === Name.toLowerCase())) {
        feedback.textContent = '請輸入不重複的分類名稱。';
        return;
      }
      if (!existing && data.Categories.length >= 32) { feedback.textContent = '最多 32 個分類。'; return; }
      const group = existing || { Id: profileId('words', data.Categories), Name, Enabled: true, Entries: [] };
      group.Name = Name;
      if (!existing) data.Categories.push(group);
      groupName.value = '';
      mark();
      draw(group.Id);
    }
    const remove = button('刪除空分類', () => {
      const group = data.Categories.find(item => item.Id === target.value);
      if (!group) { feedback.textContent = '先在「搬移到」選擇分類。'; return; }
      if (group.Entries.length) { feedback.textContent = '請先移出分類中的詞，再刪除分類。'; return; }
      // A category that had members in the last saved snapshot cannot be
      // removed by combining move + delete in a single unverified write.
      if (savedMembers.has(group.Id)) { feedback.textContent = '請先儲存移動詞語的變更，再刪除分類。'; return; }
      data.Categories = data.Categories.filter(item => item !== group);
      groupChecks.delete(group.Id);
      if (scope.value === group.Id) checks.clear();
      mark();
      draw('');
    });
    let savedMembers = new Set();
    const remember = () => { savedMembers = new Set(data.Categories.filter(group => group.Entries.length).map(group => group.Id)); };
    const save = button('儲存分類', async () => {
      if (!dirty || pending) return;
      const started = generation;
      pending = controls.disabled = true;
      try {
        const result = await invoke('word_categories_save', { categories: data });
        if (started !== generation) return;
        data = result;
        remember();
        dirty = false;
        feedback.textContent = '已儲存語音熱詞分類。';
        draw();
        onSaved(result);
      } catch (err) {
        if (started === generation) feedback.textContent = typeof err === 'string' ? err : '無法儲存分類，原檔未變更。';
      } finally {
        if (started === generation) pending = controls.disabled = false;
      }
    });
    function mark() {
      dirty = true;
      save.disabled = false;
      feedback.textContent = '還沒儲存；只影響後續錄音，不改注音的詞庫。';
    }

    function drawGroups(focus) {
      groups.replaceChildren();
      data.Categories.forEach((group, index) => {
        const choose = Object.assign(make('input'), { type: 'checkbox', checked: groupChecks.has(group.Id) });
        const label = make('label');
        label.append(choose, document.createTextNode(' ' + group.Name + '：' + (group.Enabled ? '已啟用' : '已停用')));
        choose.addEventListener('change', () => choose.checked ? groupChecks.add(group.Id) : groupChecks.delete(group.Id));
        const move = (offset, direction) => {
          const it = button(direction, () => {
            const next = index + offset;
            if (next < 0 || next >= data.Categories.length) return;
            [data.Categories[index], data.Categories[next]] = [data.Categories[next], data.Categories[index]];
            mark();
            draw(target.value, group.Id);
          });
          it.disabled = index + offset < 0 || index + offset >= data.Categories.length;
          it.setAttribute('aria-label', group.Name + ' ' + direction);
          return it;
        };
        const line = container(label, move(-1, '往上'), move(1, '往下'));
        groups.append(line);
        if (group.Id === focus) choose.focus();
      });
    }

    function visibleEntries() {
      const all = new Map(words.map(entry => [key(entry), entry]));
      for (const group of data.Categories) for (const entry of group.Entries) {
        if (!all.has(key(entry))) all.set(key(entry), entry);
      }
      return [...all.values()];
    }

    function drawWords() {
      const master = new Set(words.map(key));
      const memberships = new Map(data.Categories.flatMap((group, rank) =>
        group.Entries.map(entry => [key(entry), { group, rank }])));
      const search = filter.value.trim().toLowerCase();
      const shown = visibleEntries().filter(entry => {
        const group = memberships.get(key(entry))?.group;
        return (scope.value === '*' || (group?.Id ?? '') === scope.value)
          && [entry.word, entry.reading, group?.Name ?? ''].some(value => value.toLowerCase().includes(search));
      });
      if (sort.value === 'name') shown.sort((a, b) => a.word.localeCompare(b.word, 'zh-Hant'));
      if (sort.value === 'group') shown.sort((a, b) =>
        (memberships.get(key(a))?.rank ?? data.Categories.length) - (memberships.get(key(b))?.rank ?? data.Categories.length));
      list.replaceChildren(note(shown.length > 200
        ? '找到 ' + shown.length + ' 詞，先顯示 200 詞；可縮小搜尋範圍。' : '找到 ' + shown.length + ' 詞。'));
      for (const entry of shown.slice(0, 200)) {
        const id = key(entry);
        const group = memberships.get(id)?.group;
        const check = Object.assign(make('input'), { type: 'checkbox', checked: checks.has(id) });
        check.addEventListener('change', () => check.checked ? checks.add(id) : checks.delete(id));
        const row = make('p');
        const label = make('label');
        label.append(check, document.createTextNode(' ' + entry.word + '　' + entry.reading + '　'
          + (group?.Name ?? '未分類') + (master.has(id) ? '' : '（已不在原詞表）')));
        row.append(label);
        list.append(row);
      }
    }

    function draw(selected = target.value, focus) {
      const previousScope = scope.value || (scope.options.length ? '' : '*');
      scope.replaceChildren(option('*', '所有分類'), option('', '未分類'),
        ...data.Categories.map(group => option(group.Id, group.Name)));
      scope.value = ['', '*'].includes(previousScope) || data.Categories.some(group => group.Id === previousScope) ? previousScope : '*';
      target.replaceChildren(option('', '未分類'), ...data.Categories.map(group => option(group.Id, group.Name)));
      target.value = data.Categories.some(group => group.Id === selected) ? selected : '';
      drawGroups(focus);
      drawWords();
      save.disabled = !dirty;
    }
    filter.addEventListener('input', changeFilter);
    sort.addEventListener('change', changeFilter);
    scope.addEventListener('change', changeFilter);
    controls.append(
      note('分類只套用語音，不會修改原詞表、注音候選或匯入匯出格式。'),
      container(field('分類名稱', groupName), add, rename, remove),
      groups, container(button('啟用勾選分類', () => activate(true)), button('停用勾選分類', () => activate(false))),
      container(field('搜尋詞語', filter), field('只顯示', scope), field('排序', sort)),
      container(field('搬移到', target), assign), list, save);
    details.append(make('summary', '語音熱詞分類'), controls, feedback);
    root.replaceChildren(details);
    root.hidden = true;

    return {
      async show(entries) {
        root.hidden = false;
        words = entries;
        checks.clear();
        if (data) { draw(); return data; }
        const started = ++generation;
        controls.disabled = true;
        feedback.textContent = '讀取分類…';
        try {
          const loaded = await invoke('word_categories_load');
          if (started !== generation) return null;
          data = loaded;
          remember();
          controls.disabled = false;
          feedback.textContent = '';
          draw();
          return loaded;
        } catch (err) {
          if (started === generation) feedback.textContent = typeof err === 'string' ? err : '無法讀取分類。';
          return null;
        }
      },
      hide() {
        ++generation;
        root.hidden = true;
        details.open = false;
        data = null;
        words = [];
        checks.clear();
        groupChecks.clear();
        dirty = pending = false;
        filter.value = groupName.value = '';
        scope.value = '*';
      },
    };
  }

  function mountPromptPresets(root, { save }) {
    let all = [], selected = '', editing = '', pending = false, dirty = false;
    const controls = make('fieldset');
    controls.className = 'voice-profile-controls voice-profile-prompts';
    controls.append(make('legend', '潤稿模式'));
    const choice = make('select');
    const editor = make('select');
    const name = Object.assign(make('input'), { type: 'text', maxLength: 64 });
    const prompt = Object.assign(make('textarea'), { maxLength: 500, rows: 3 });
    const language = make('select');
    language.append(option('', '和說的話相同'), option('en', '英文'), option('zh-TW', '繁體中文'));
    const feedback = note('');
    function mark() {
      dirty = true;
      submit.disabled = false;
      feedback.textContent = '還沒儲存。';
    }
    const submit = button('儲存潤稿模式', async () => {
      if (pending || !dirty) return;
      pending = controls.disabled = true;
      try {
        if (!await save(all, selected || null)) throw new Error('未儲存');
        dirty = false;
        submit.disabled = true;
        feedback.textContent = '已儲存潤稿模式。';
      } catch (err) {
        feedback.textContent = typeof err === 'string' ? err : '無法儲存潤稿模式。';
      } finally {
        pending = controls.disabled = false;
      }
    });

    function draw() {
      const choices = () => all.map(item => option(item.Id, item.Name));
      choice.replaceChildren(option('', '沿用原本設定'), ...choices());
      editor.replaceChildren(option('', '新增模式'), ...choices());
      choice.value = selected;
      editor.value = editing;
      const current = all.find(item => item.Id === editing);
      name.value = current?.Name ?? '';
      prompt.value = current?.Note ?? '';
      language.value = current?.Language ?? '';
    }
    editor.addEventListener('change', () => { editing = editor.value; draw(); });
    choice.addEventListener('change', () => { selected = choice.value; mark(); });
    const update = button('確認編輯', () => {
      const Name = name.value.trim();
      if (!Name || all.some(item => item.Id !== editing && item.Name.toLowerCase() === Name.toLowerCase())) {
        feedback.textContent = '請輸入不重複的模式名稱。';
        return;
      }
      if (!editing && all.length >= 16) { feedback.textContent = '最多 16 組潤稿模式。'; return; }
      const Id = editing || profileId('prompt', all);
      const next = { Id, Name, Note: prompt.value, Language: language.value };
      all = editing ? all.map(item => item.Id === Id ? next : item) : [...all, next];
      editing = Id;
      mark();
      draw();
    });
    const forget = button('移除這組', () => {
      if (!editing) return;
      all = all.filter(item => item.Id !== editing);
      if (selected === editing) selected = '';
      editing = '';
      mark();
      draw();
    });
    const details = make('details');
    controls.append(field('預設模式', choice),
      note('只在啟用 AI 潤稿時使用這個模式，不會變更服務、模型或金鑰。'),
      field('管理模式', editor), field('模式名稱', name), field('補充說明', prompt), field('輸出語言', language),
      container(update, forget), submit, feedback);
    details.append(make('summary', '多組潤稿模式'), controls);
    root.replaceChildren(details);
    return {
      show(presets, selection) {
        // Main settings saving rerenders the page while this editor is
        // open. Never replace an in-progress edit with a stale snapshot.
        if (pending || dirty) return;
        all = presets.map(item => ({ ...item }));
        selected = all.some(item => item.Id === selection) ? selection : '';
        if (!all.some(item => item.Id === editing)) editing = '';
        submit.disabled = true;
        draw();
      },
    };
  }

  window.tingziProfiles = Object.freeze({ mountWordCategories, mountPromptPresets });
})();
