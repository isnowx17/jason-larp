// The page: shows the state the main process sends and passes the clicks on.
const api = window.launcher;
const $ = (s) => document.querySelector(s);

const LABEL = {
  resolution: 'Çözünürlük',
  frame_rate: 'FPS',
  upscaler: 'Ölçekleyici',
  upscaler_mode: 'Ölçek modu',
  frame_generation: 'Kare üretimi',
  reflex: 'Reflex',
  motion_blur: 'Hareket bulanıklığı',
  first_person: 'Birinci şahıs',
};

const VALUE = {
  default: 'Varsayılan',
  off: 'Kapalı',
  on: 'Açık',
  dlss: 'DLSS',
  fsr: 'FSR',
  quality: 'Kalite',
  balanced: 'Dengeli',
  performance: 'Performans',
  'ultra performance': 'Ultra performans',
  boost: 'Boost',
};

const valueText = (key, v) => {
  if (key === 'resolution' && /^\d+x\d+$/.test(v)) return v.replace('x', ' × ');
  return VALUE[v] ?? v;
};

const PHASE = {
  off: { text: 'Hazır', cls: '' },
  starting: { text: 'Açılıyor', cls: 'busy' },
  preparing: { text: 'Hazırlanıyor', cls: 'busy' },
  playing: { text: 'Oyunda', cls: 'live' },
  closing: { text: 'Kapanıyor', cls: 'warn' },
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

function render(s) {
  $('#main').hidden = !s.found;
  $('#missing').hidden = s.found;
  if (!s.found) return;

  const phase = PHASE[s.game.phase] ?? PHASE.off;
  let text = phase.text;
  if (s.game.phase === 'preparing' && Number.isFinite(s.game.percent)) text += ` %${s.game.percent}`;
  if (s.game.phase === 'off' && !s.gameFound) text = 'Oyun klasörü yok';
  $('#status').className = `status ${s.game.phase === 'off' && !s.gameFound ? 'warn' : phase.cls}`;
  $('#status-text').textContent = text;
  $('#version').textContent = s.version ? `v${s.version}` : '';

  const locked = s.game.phase !== 'off';
  for (const b of document.querySelectorAll('[data-console]')) {
    b.classList.toggle('on', b.dataset.console === s.console);
    b.disabled = locked;
  }
  renderFields(s, locked);

  const dirEl = $('#game-dir');
  dirEl.textContent = s.gameDir || '—';
  dirEl.title = s.gameDir || '';
  dirEl.classList.toggle('bad', !s.gameFound);
  $('#choose-game').disabled = locked;

  const play = $('#play');
  play.classList.toggle('stop', ['starting', 'preparing', 'playing'].includes(s.game.phase));
  play.classList.toggle('force', s.game.phase === 'closing');
  $('#play-text').textContent =
    s.game.phase === 'off' ? 'Oyna' : s.game.phase === 'closing' ? 'Zorla kapat' : 'Kapat';
  play.disabled = s.game.phase === 'off' && !s.gameFound;
  play.dataset.phase = s.game.phase;
}

$('#play').addEventListener('click', async () => {
  const phase = $('#play').dataset.phase;
  render(phase === 'off' ? await api.play() : await api.stop());
});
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
