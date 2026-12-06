// The page: shows the state the main process sends and passes the clicks on.
const api = window.launcher;
const $ = (s) => document.querySelector(s);

const LABEL = {
  resolution: 'Resolution',
  frame_rate: 'Frame rate',
  upscaler: 'Upscaler',
  upscaler_mode: 'Upscaler mode',
  frame_generation: 'Frame generation',
  reflex: 'Reflex',
  motion_blur: 'Motion blur',
  first_person: 'First person',
};

const VALUE = {
  default: 'Default',
  off: 'Off',
  on: 'On',
  dlss: 'DLSS',
  fsr: 'FSR',
  quality: 'Quality',
  balanced: 'Balanced',
  performance: 'Performance',
  'ultra performance': 'Ultra performance',
  boost: 'Boost',
};

const valueText = (key, v) => {
  if (key === 'resolution' && /^\d+x\d+$/.test(v)) return v.replace('x', ' × ');
  return VALUE[v] ?? v;
};

const PHASE = {
  off: { text: 'Ready', cls: '' },
  starting: { text: 'Starting', cls: 'busy' },
  preparing: { text: 'Preparing', cls: 'busy' },
  playing: { text: 'Playing', cls: 'live' },
  closing: { text: 'Closing', cls: 'warn' },
};

let shape = '';

function renderFields(s, locked) {
  const host = $('#fields');
  const next = s.fields.map((f) => `${f.file}:${f.key}:${f.values.join('|')}`).join(',');
  if (next !== shape) {
    shape = next;
    host.innerHTML = '';
    for (const f of s.fields) {
      const row = document.createElement('div');
      row.className = 'row';
      const label = document.createElement('label');
      label.textContent = LABEL[f.key] ?? f.key;
      const select = document.createElement('select');
      select.dataset.file = f.file;
      select.dataset.key = f.key;
      for (const v of f.values) {
        const option = document.createElement('option');
        option.value = v;
        option.textContent = valueText(f.key, v);
        select.append(option);
      }
      select.addEventListener('change', async () => render(await api.set(f.file, f.key, select.value)));
      label.htmlFor = select.id = `f-${f.key}`;
      row.append(label, select);
      host.append(row);
    }
  }
  for (const f of s.fields) {
    const select = host.querySelector(`select[data-key="${f.key}"]`);
    if (!select) continue;
    if (!f.values.includes(f.value)) {
      // A value the list does not name (set by hand): shown as it is.
      if (![...select.options].some((o) => o.value === f.value)) {
        const option = document.createElement('option');
        option.value = f.value;
        option.textContent = valueText(f.key, f.value);
        select.append(option);
      }
    }
    select.value = f.value;
    select.disabled = locked;
  }
}

function renderInstall(s) {
  const inst = s.install;
  const busy = Boolean(inst) && inst.stage !== 'failed';
  let text = 'Not installed';
  let cls = 'warn';
  let button = 'Download Jason Larp';
  if (inst && inst.stage === 'download') {
    text = Number.isFinite(inst.percent) ? `Downloading ${inst.percent}%` : 'Downloading';
    button = text;
    cls = 'busy';
  } else if (inst && inst.stage === 'extract') {
    text = button = 'Installing';
    cls = 'busy';
  } else if (inst && inst.stage === 'failed') {
    text = 'Download failed';
    button = 'Retry download';
  }
  $('#status').className = `status ${cls}`;
  $('#status').title = inst && inst.error ? inst.error : '';
  $('#status-text').textContent = text;
  $('#version').textContent = s.launcher ? `v${s.launcher}` : '';
  $('#install-dir').textContent = s.installBase || '';
  $('#install-dir').title = s.installBase || '';
  $('#choose-install').disabled = busy;
  $('#choose-larp').disabled = busy;
  const play = $('#play');
  play.classList.add('long');
  play.classList.remove('stop', 'force');
  $('#play-text').textContent = button;
  play.disabled = busy;
  play.dataset.phase = 'install';
}

function renderSelfUpdate(s) {
  const up = s.selfUpdate;
  const text = up.stage === 'download' && Number.isFinite(up.percent)
    ? `Updating launcher ${up.percent}%`
    : 'Restarting';
  $('#status').className = 'status busy';
  $('#status-text').textContent = text;
  const play = $('#play');
  play.classList.add('long');
  $('#play-text').textContent = text;
  play.disabled = true;
  play.dataset.phase = 'self-update';
}

let tab = 'settings';

function showTab(name) {
  tab = name;
  for (const b of document.querySelectorAll('[data-tab]')) b.classList.toggle('on', b.dataset.tab === name);
  $('#tab-settings').hidden = name !== 'settings';
  $('#tab-saves').hidden = name !== 'saves';
}

function renderSaves(s, locked) {
  const sv = s.saves;
  const host = $('#saves-list');
  const busy = sv.busy && sv.busy.stage !== 'failed' ? sv.busy : null;
  host.replaceChildren();
  if (!sv.list) {
    const p = document.createElement('div');
    p.className = 'saves-empty';
    p.textContent = 'Loading';
    host.append(p);
  } else if (!sv.list.length) {
    const p = document.createElement('div');
    p.className = 'saves-empty';
    p.textContent = sv.busy && sv.busy.error ? 'Could not load the saves' : 'No saves';
    host.append(p);
  }
  for (const name of sv.list || []) {
    const row = document.createElement('div');
    row.className = 'save';
    const label = document.createElement('span');
    label.className = 'name';
    label.textContent = name;
    const button = document.createElement('button');
    button.className = 'chip small';
    const span = document.createElement('span');
    let text = 'Install';
    if (busy && busy.name === name) {
      text = busy.stage === 'download' && Number.isFinite(busy.percent) ? `${busy.percent}%` : 'Installing';
    } else if (sv.installed === name) {
      text = 'Installed';
      row.classList.add('on');
    } else if (sv.busy && sv.busy.stage === 'failed' && sv.busy.name === name) {
      text = 'Retry';
      button.title = sv.busy.error || '';
    }
    span.textContent = text;
    button.append(span);
    button.disabled = locked || Boolean(busy) || sv.installed === name;
    button.addEventListener('click', async () => render(await api.installSave(name)));
    row.append(label, button);
    host.append(row);
  }
  const restore = $('#restore-saves');
  restore.hidden = !sv.backup;
  restore.disabled = locked || Boolean(busy);
}

function render(s) {
  if (s.selfUpdate) return renderSelfUpdate(s);
  $('#settings-panel').hidden = !s.found;
  $('#install-panel').hidden = s.found;
  for (const b of document.querySelectorAll('[data-open="folder"], [data-open="log"]')) b.hidden = !s.found;
  if (!s.found) return renderInstall(s);
  $('#play').classList.remove('long');
  $('#status').title = '';

  const phase = PHASE[s.game.phase] ?? PHASE.off;
  let text = phase.text;
  if (s.game.phase === 'preparing' && Number.isFinite(s.game.percent)) text += ` ${s.game.percent}%`;
  if (s.game.phase === 'off' && !s.gameFound) text = 'Game folder missing';
  $('#status').className = `status ${s.game.phase === 'off' && !s.gameFound ? 'warn' : phase.cls}`;
  $('#status-text').textContent = text;
  const shown = s.release || s.version || s.launcher;
  $('#version').textContent = shown ? `v${shown}` : '';

  const locked = s.game.phase !== 'off';
  for (const b of document.querySelectorAll('[data-console]')) {
    b.classList.toggle('on', b.dataset.console === s.console);
    b.disabled = locked;
  }
  renderFields(s, locked);
  renderSaves(s, locked);

  const dirEl = $('#game-dir');
  dirEl.textContent = s.gameDir || '—';
  dirEl.title = s.gameDir || '';
  dirEl.classList.toggle('bad', !s.gameFound);
  $('#choose-game').disabled = locked;

  const play = $('#play');
  play.classList.toggle('stop', ['starting', 'preparing', 'playing'].includes(s.game.phase));
  play.classList.toggle('force', s.game.phase === 'closing');
  $('#play-text').textContent =
    s.game.phase === 'off' ? 'Play' : s.game.phase === 'closing' ? 'Force close' : 'Close';
  play.disabled = s.game.phase === 'off' && !s.gameFound;
  play.dataset.phase = s.game.phase;

  // An update: offered, under way, or failed (Play stays then).
  if (s.game.phase !== 'off') return;
  const up = s.updating;
  if (up && up.stage !== 'failed') {
    const text = up.stage === 'download' && Number.isFinite(up.percent) ? `Updating ${up.percent}%` : 'Updating';
    $('#status').className = 'status busy';
    $('#status-text').textContent = text;
    $('#play-text').textContent = text;
    play.disabled = true;
    play.dataset.phase = 'updating';
  } else if (s.update) {
    $('#status').className = 'status busy';
    const tag = document.createElement('span');
    tag.className = 'tag';
    tag.textContent = s.update.tag;
    $('#status-text').replaceChildren(tag, document.createTextNode(' available'));
    $('#play-text').textContent = 'Update';
    play.disabled = false;
    play.dataset.phase = 'update';
  } else if (up && up.stage === 'failed') {
    $('#status').className = 'status warn';
    $('#status').title = up.error || '';
    $('#status-text').textContent = 'Update failed';
  }
}

$('#play').addEventListener('click', async () => {
  const phase = $('#play').dataset.phase;
  if (phase === 'install') return render(await api.install());
  if (phase === 'update') return render(await api.update());
  render(phase === 'off' ? await api.play() : await api.stop());
});
for (const b of document.querySelectorAll('[data-tab]')) {
  b.addEventListener('click', async () => {
    showTab(b.dataset.tab);
    if (b.dataset.tab === 'saves') render(await api.savesList());
  });
}
$('#restore-saves').addEventListener('click', async () => render(await api.restoreSaves()));
$('#choose-install').addEventListener('click', async () => render(await api.chooseInstall()));
for (const b of document.querySelectorAll('[data-console]')) {
  b.addEventListener('click', async () => render(await api.setConsole(b.dataset.console)));
}
for (const b of document.querySelectorAll('[data-open]')) {
  b.addEventListener('click', () => api.open(b.dataset.open));
}
for (const b of document.querySelectorAll('[data-window]')) {
  b.addEventListener('click', () => api.window(b.dataset.window));
}
$('#choose-game').addEventListener('click', async () => render(await api.chooseGame()));
$('#choose-larp').addEventListener('click', async () => render(await api.chooseLarp()));

api.onState(render);
api.state().then(render);
