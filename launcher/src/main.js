// Jason Larp Launcher: the main process. It finds the Larp folder (bin\larp.exe and bin\launch.ps1 beside
// options.ini), reads and writes the options the game starts with (options.ini) and the layer's settings
// (data\<title>\settings.ini) line by line so their comments stay, starts the game through bin\launch.ps1
// as series-s.cmd and series-x.cmd do, and follows it through the process list and logs\play.log.

const { app, BrowserWindow, ipcMain, dialog, shell } = require('electron');
const path = require('node:path');
const fs = require('node:fs');
const { spawn, execFile } = require('node:child_process');

// JLL_USER_DATA: another folder for the launcher's own settings (tests; Electron reads AppData from Windows,
// not from %APPDATA%).
if (process.env.JLL_USER_DATA) app.setPath('userData', process.env.JLL_USER_DATA);

const RELEASES = 'https://github.com/isnowx17/jason-larp/releases';

// --- the launcher's own settings -------------------------------------------------------------------------

const configFile = () => path.join(app.getPath('userData'), 'config.json');

function readConfig() {
  try {
    return JSON.parse(fs.readFileSync(configFile(), 'utf8'));
  } catch {
    return {};
  }
}

function writeConfig(change) {
  const config = { ...readConfig(), ...change };
  fs.mkdirSync(path.dirname(configFile()), { recursive: true });
  fs.writeFileSync(configFile(), JSON.stringify(config, null, 2));
  return config;
}

// --- the Larp folder ---------------------------------------------------------------------------------------

function isLarpDir(dir) {
  return Boolean(dir)
    && fs.existsSync(path.join(dir, 'bin', 'larp.exe'))
    && fs.existsSync(path.join(dir, 'bin', 'launch.ps1'))
    && fs.existsSync(path.join(dir, 'options.ini'));
}

/** Where "Download Jason Larp" puts the package (a Larp folder inside it). */
function installBase() {
  return readConfig().installBase || path.join(process.env.LOCALAPPDATA || app.getPath('home'), 'JasonLarp');
}

function findLarpDir() {
  const candidates = [
    readConfig().larpDir,
    path.join(installBase(), 'Larp'),
    process.env.PORTABLE_EXECUTABLE_DIR,
    path.dirname(process.execPath),
    process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'CNF-Larp'),
  ];
  return candidates.find(isLarpDir) || null;
}

/** The folder under data\ that holds the title's settings.ini. */
function settingsFile(dir) {
  const data = path.join(dir, 'data');
  let names = [];
  try {
    names = fs.readdirSync(data);
  } catch {
    return null;
  }
  for (const name of names) {
    const file = path.join(data, name, 'settings.ini');
    if (fs.existsSync(file)) return file;
  }
  return null;
}

// --- ini files, line by line ---------------------------------------------------------------------------

function readText(file) {
  let text = fs.readFileSync(file, 'utf8');
  const bom = text.charCodeAt(0) === 0xfeff;
  if (bom) text = text.slice(1);
  const eol = text.includes('\r\n') ? '\r\n' : '\n';
  return { lines: text.split(/\r?\n/), bom, eol };
}

function writeText(file, { lines, bom, eol }) {
  fs.writeFileSync(file, (bom ? '﻿' : '') + lines.join(eol), 'utf8');
}

const KEY_LINE = /^\s*([A-Za-z0-9_]+)\s*=\s*(.*?)\s*$/;

/** Where `key` stands (in `section`, or anywhere if none), with the values its comment lists. */
function findKey(lines, key, section) {
  let current = null;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const head = line.match(/^\s*\[(.+)\]\s*$/);
    if (head) {
      current = head[1];
      continue;
    }
    const m = line.match(KEY_LINE);
    if (!m || m[1] !== key || (section && current !== section)) continue;
    let values = null;
    for (let j = i - 1; j >= 0 && /^\s*;/.test(lines[j]); j--) {
      const v = lines[j].match(/^\s*;\s*Values:\s*(.+?)(?:\.\s|\.$|$)/);
      if (v) {
        values = v[1].split(',').map((s) => s.trim()).filter(Boolean);
        break;
      }
    }
    return { index: i, value: m[2], values };
  }
  return null;
}

function iniGet(file, key, section) {
  try {
    return findKey(readText(file).lines, key, section);
  } catch {
    return null;
  }
}

function iniSet(file, key, value, section) {
  const text = readText(file);
  const found = findKey(text.lines, key, section);
  if (!found) throw new Error(`${key} not in ${file}`);
  const old = text.lines[found.index];
  text.lines[found.index] = old.replace(/=\s*.*$/, `= ${value}`);
  writeText(file, text);
}

// --- the game's folder: options.ini's game_dir (an AmericasLauncher folder) or game-dir.txt (the community
// package's, written by configure.ps1) ---------------------------------------------------------------------

function readGameDir(dir) {
  const at = iniGet(path.join(dir, 'options.ini'), 'game_dir');
  if (at) return at.value;
  try {
    return fs.readFileSync(path.join(dir, 'game-dir.txt'), 'utf8').replace(/^\ufeff/, '').split(/\r?\n/)[0].trim();
  } catch {
    return '';
  }
}

function writeGameDir(dir, gameDir) {
  const options = path.join(dir, 'options.ini');
  if (iniGet(options, 'game_dir')) iniSet(options, 'game_dir', gameDir);
  else fs.writeFileSync(path.join(dir, 'game-dir.txt'), `${gameDir}\r\n`, 'utf8');
}

const isGameDir = (gameDir) => Boolean(gameDir) && fs.existsSync(path.join(gameDir, 'game_scarlett_master.exe'));

async function chooseGameDir() {
  const dir = findLarpDir();
  if (!dir) return;
  const pick = await dialog.showOpenDialog(win, {
    title: 'Game folder (game_scarlett_master.exe)',
    properties: ['openDirectory'],
  });
  const gameDir = pick.canceled ? null : pick.filePaths[0];
  if (isGameDir(gameDir)) writeGameDir(dir, gameDir);
}

// --- what the window shows -------------------------------------------------------------------------------

/** options.ini's keys the launcher sets, and the values its comments name. */
const OPTIONS = {
  resolution: ['default', '3840x2160', '2560x1440', '1920x1080', '1664x936', '1280x720'],
  frame_rate: ['30', '40', '60'],
};

/** settings.ini's [picture] keys the launcher sets (their values come from the file's comments). */
const PICTURE = ['upscaler', 'upscaler_mode', 'frame_generation', 'reflex', 'motion_blur', 'first_person'];

/** Values for keys the menu over the game (F10) wrote without a comment (crates/larp-game settings.rs). */
const FALLBACK = { first_person: ['default', 'off', 'on'] };

const valuesOf = (key, at) => (at && (at.values || FALLBACK[key])) || null;

let version = null;

function readVersion(dir) {
  version = null;
  execFile(path.join(dir, 'bin', 'larp.exe'), ['--version'], { windowsHide: true, timeout: 10000 }, (err, out) => {
    const m = !err && String(out).match(/(\d+)\.(\d+)\.(\d+)/);
    version = m ? (m[3] === '0' ? `${m[1]}.${m[2]}` : `${m[1]}.${m[2]}.${m[3]}`) : null;
    sendState();
  });
}

function state() {
  const dir = findLarpDir();
  if (!dir) return { found: false, installBase: installBase(), install, selfUpdate, launcher: app.getVersion() };
  const options = path.join(dir, 'options.ini');
  const settings = settingsFile(dir);
  const fields = [];
  for (const [key, values] of Object.entries(OPTIONS)) {
    const at = iniGet(options, key);
    if (at) fields.push({ file: 'options', key, value: at.value, values });
  }
  if (settings) {
    for (const key of PICTURE) {
      const at = iniGet(settings, key, 'picture');
      const values = valuesOf(key, at);
      if (values) fields.push({ file: 'settings', key, value: at.value, values });
    }
  }
  const gameDir = readGameDir(dir);
  return {
    found: true,
    dir,
    gameDir,
    gameFound: isGameDir(gameDir),
    console: readConfig().console === 'x' ? 'x' : 's',
    version,
    release: installedRelease(dir),
    update: update ? { tag: update.tag } : null,
    updating,
    selfUpdate,
    launcher: app.getVersion(),
    saves: savesState(dir),
    fields,
    game: game,
  };
}

// --- the game ------------------------------------------------------------------------------------------------

/** What the game is doing: off, starting, preparing (with a percent), playing or closing. */
let game = { phase: 'off' };

function running(callback) {
  execFile('tasklist', ['/FI', 'IMAGENAME eq larp.exe', '/FO', 'CSV', '/NH'], { windowsHide: true }, (err, out) => {
    callback(!err && /"larp\.exe"/i.test(String(out)));
  });
}

/** The end of the run's log: whether the title has its input, and how far the pipelines are. */
function progress(dir) {
  for (const name of ['play.log.err', 'play.log']) {
    const file = path.join(dir, 'logs', name);
    let text;
    try {
      const stat = fs.statSync(file);
      const fd = fs.openSync(file, 'r');
      const size = Math.min(stat.size, 256 * 1024);
      const buffer = Buffer.alloc(size);
      fs.readSync(fd, buffer, 0, size, stat.size - size);
      fs.closeSync(fd);
      text = buffer.toString('utf8');
    } catch {
      continue;
    }
    if (/gets its input/.test(text)) return { input: true };
    const timings = [...text.matchAll(/finished=(\d+)[^\n]*?waiting=(\d+)/g)];
    const queued = text.match(/queued=(\d+)/);
    if (timings.length) {
      const [, finished, waiting] = timings[timings.length - 1].map(Number);
      const all = finished + waiting;
      return { input: false, percent: all ? Math.floor((finished / all) * 100) : 0 };
    }
    return { input: false, percent: queued ? 0 : null };
  }
  return { input: false, percent: null };
}

function watch() {
  const dir = findLarpDir();
  running((up) => {
    const before = game.phase;
    if (!up) {
      if (game.phase !== 'starting' || Date.now() - startedAt > STARTING_FOR) game = { phase: 'off' };
    } else if (game.phase !== 'closing') {
      const p = dir ? progress(dir) : { input: true };
      game = p.input ? { phase: 'playing' } : { phase: 'preparing', percent: p.percent };
    }
    if (before !== game.phase || game.phase === 'preparing') sendState();
  });
}

/** When Play was pressed: the game counts as starting until larp.exe shows, at most this long. */
let startedAt = 0;
const STARTING_FOR = 90 * 1000;

/**
 * Starts bin\launch.ps1 as series-s.cmd and series-x.cmd do, through the WMI service (startOutside): a
 * child of ours started detached had no console and its PowerShell ended at once without running the
 * script, and one started attached would be in the portable exe's job and end with the launcher.
 */
function launch() {
  const dir = findLarpDir();
  if (!dir || game.phase !== 'off') return;
  const q = (v) => `'${v.replace(/'/g, "''")}'`;
  const args = ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', path.join(dir, 'bin', 'launch.ps1')];
  if (readConfig().console !== 'x') args.push('-SeriesS');
  const script = `Set-Location -LiteralPath ${q(dir)}; & powershell.exe ${args.map((a) => q(a)).join(' ')}`;
  game = { phase: 'starting' };
  startedAt = Date.now();
  startOutside(script).catch(() => {
    game = { phase: 'off' };
    sendState();
  });
  sendState();
}

function stop() {
  if (game.phase === 'off') return;
  const force = game.phase === 'closing';
  game = { phase: 'closing' };
  sendState();
  if (force) {
    execFile('taskkill', ['/IM', 'larp.exe', '/F'], { windowsHide: true }, () => {});
    return;
  }
  const close = 'Get-Process larp -ErrorAction SilentlyContinue | ForEach-Object { $null = $_.CloseMainWindow() }';
  execFile('powershell.exe', ['-NoProfile', '-Command', close], { windowsHide: true }, () => {});
}

// --- Download Jason Larp ----------------------------------------------------------------------------------
// The community package (gamingwithhomie/larp's latest Windows NVIDIA FULL zip: larp.exe, the scripts, DLSS,
// FSR and D3D12's libraries) with jason-larp's latest UPDATE zip over it (its larp.exe and shader
// replacements), both from GitHub, unpacked into the install folder; then the game's folder is asked for.

/** The install under way: stage (download, extract, failed) and the share done. */
let install = null;

function setInstall(stage, share) {
  install = { stage, percent: share === undefined ? null : Math.floor(share * 100) };
  sendState();
}

const GITHUB = { 'User-Agent': 'jason-larp-launcher', Accept: 'application/vnd.github+json' };

async function latestAsset(repo, pattern) {
  const res = await fetch(`https://api.github.com/repos/${repo}/releases/latest`, { headers: GITHUB });
  if (!res.ok) throw new Error(`${repo}: ${res.status}`);
  const release = await res.json();
  const asset = (release.assets || []).find((a) => pattern.test(a.name));
  if (!asset) throw new Error(`${repo} ${release.tag_name}: no ${pattern}`);
  return { url: asset.browser_download_url, size: asset.size, name: asset.name };
}

async function download(url, file, onShare) {
  const res = await fetch(url, { headers: { 'User-Agent': GITHUB['User-Agent'] }, redirect: 'follow' });
  if (!res.ok || !res.body) throw new Error(`${url}: ${res.status}`);
  const total = Number(res.headers.get('content-length')) || 0;
  const out = fs.createWriteStream(file);
  let got = 0;
  let shown = -1;
  for await (const chunk of res.body) {
    got += chunk.length;
    if (!out.write(chunk)) await new Promise((r) => out.once('drain', r));
    const share = total ? got / total : 0;
    if (Math.floor(share * 100) !== shown) {
      shown = Math.floor(share * 100);
      onShare(share);
    }
  }
  await new Promise((resolve, reject) => out.end((err) => (err ? reject(err) : resolve())));
}

/** Unpacks a zip with Windows' tar (bsdtar reads zip), or Expand-Archive where there is none. */
function unzip(zip, dest) {
  return new Promise((resolve, reject) => {
    fs.mkdirSync(dest, { recursive: true });
    const tar = path.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'tar.exe');
    execFile(tar, ['-xf', zip, '-C', dest], { windowsHide: true, maxBuffer: 64 << 20 }, (err) => {
      if (!err) return resolve();
      const q = (s) => `'${s.replace(/'/g, "''")}'`;
      const expand = `Expand-Archive -LiteralPath ${q(zip)} -DestinationPath ${q(dest)} -Force`;
      execFile('powershell.exe', ['-NoProfile', '-Command', expand], { windowsHide: true }, (err2) =>
        err2 ? reject(err2) : resolve());
    });
  });
}

async function installLarp(into) {
  if (install && install.stage !== 'failed') return;
  const base = into || installBase();
  const downloads = path.join(base, 'downloads');
  try {
    setInstall('download', 0);
    fs.mkdirSync(downloads, { recursive: true });
    const [larp, jason] = await Promise.all([
      latestAsset('gamingwithhomie/larp', /windows(?:-nvidia)?-FULL\.zip$/i),
      latestAsset('isnowx17/jason-larp', /windows-nvidia-UPDATE\.zip$/i),
    ]);
    const total = larp.size + jason.size || 1;
    const larpZip = path.join(downloads, larp.name);
    const jasonZip = path.join(downloads, jason.name);
    await download(larp.url, larpZip, (f) => setInstall('download', (f * larp.size) / total));
    await download(jason.url, jasonZip, (f) => setInstall('download', (larp.size + f * jason.size) / total));
    setInstall('extract');
    await unzip(larpZip, base);
    await unzip(jasonZip, base);
    fs.rmSync(downloads, { recursive: true, force: true });
    fs.rmSync(path.join(base, 'INSTALL-UPDATE.txt'), { force: true });
    const dir = path.join(base, 'Larp');
    if (!isLarpDir(dir)) throw new Error('no Larp folder in the package');
    install = null;
    update = null;
    if (into) return dir;
    writeConfig({ larpDir: dir });
    readVersion(dir);
    sendState();
    await chooseGameDir();
    sendState();
    return dir;
  } catch (e) {
    install = { stage: 'failed', error: String((e && e.message) || e) };
    sendState();
    if (into) throw e;
    return null;
  }
}

// --- updates ----------------------------------------------------------------------------------------------
// The release a Larp folder holds is the one its BUILD.txt names ("jason-larp v0.1 ..."), as jason-larp's
// update zip writes it; a folder without one (the community package, a CNF-Larp folder) holds none. When
// jason-larp's latest release is newer, Play becomes Update: its update zip is unpacked aside and its Larp
// folder copied over the Larp folder, whatever that one is named.

/** The newer release ({ tag, url, size, name }), if any; the update under way or failed. */
let update = null;
let updating = null;

function installedRelease(dir) {
  try {
    const m = fs.readFileSync(path.join(dir, 'BUILD.txt'), 'utf8').match(/^\ufeff?jason-larp v(\d+(?:\.\d+)*)/);
    return m ? m[1] : null;
  } catch {
    return null;
  }
}

function newer(a, b) {
  const x = a.replace(/^v/, '').split('.').map(Number);
  const y = b.replace(/^v/, '').split('.').map(Number);
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] || 0) - (y[i] || 0);
    if (d) return d > 0;
  }
  return false;
}

/** jason-larp's latest release from GitHub, or null (offline, or GitHub refused). */
async function latestRelease() {
  try {
    const res = await fetch('https://api.github.com/repos/isnowx17/jason-larp/releases/latest', { headers: GITHUB });
    return res.ok ? await res.json() : null;
  } catch {
    return null;
  }
}

/** Whether the next check is the first since the launcher started (the only one that updates the launcher). */
let starting = true;

async function checkUpdate() {
  const first = starting;
  starting = false;
  const release = await latestRelease();
  if (!release) return; // Offline: nothing is offered, Play stays.
  if (first && (await updateLauncher(release))) return;
  const dir = findLarpDir();
  if (!dir || (updating && updating.stage !== 'failed')) return;
  const asset = (release.assets || []).find((a) => /windows-nvidia-UPDATE\.zip$/i.test(a.name));
  const have = installedRelease(dir);
  update = asset && (!have || newer(release.tag_name, have))
    ? { tag: release.tag_name, url: asset.browser_download_url, size: asset.size, name: asset.name }
    : null;
  sendState();
}

// --- the launcher's own updates ---------------------------------------------------------------------------
// At start, when jason-larp's latest release carries a newer launcher (its version in the setup's name,
// JasonLarpLauncher-<version>-setup.exe): the portable exe downloads the new portable exe beside itself and
// quits, and a hidden PowerShell waits for it to end, puts the new file in its place (same path, so
// shortcuts stay) and starts it; an installed launcher runs the new setup silently, which starts it again.

/** The launcher's update under way: download (with the share done) or restart. */
let selfUpdate = null;

function launcherAssets(release) {
  const assets = release.assets || [];
  const setup = assets.find((a) => /^JasonLarpLauncher-\d+(?:\.\d+)+-setup\.exe$/i.test(a.name));
  const portable = assets.find((a) => /^JasonLarpLauncher-\d+(?:\.\d+)+-portable\.exe$/i.test(a.name));
  const version = setup && setup.name.match(/^JasonLarpLauncher-(\d+(?:\.\d+)+)-setup\.exe$/i)[1];
  return version ? { version, setup, portable } : null;
}

/**
 * Runs a PowerShell script in a process of its own that outlives the launcher. A child of ours is in the
 * job the portable exe's stub keeps its app in, and ends with it: the helper that swapped the exe was gone
 * before it could. Win32_Process.Create makes the process from the WMI service instead, outside that job.
 */
function startOutside(script) {
  const encoded = Buffer.from(script, 'utf16le').toString('base64');
  const command = `powershell.exe -NoProfile -WindowStyle Hidden -EncodedCommand ${encoded}`;
  const create = `$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = '${command}' }; exit $r.ReturnValue`;
  return new Promise((resolve, reject) => {
    execFile('powershell.exe', ['-NoProfile', '-Command', create], { windowsHide: true }, (err) =>
      err ? reject(err) : resolve());
  });
}

async function updateLauncher(release) {
  if (!app.isPackaged || game.phase !== 'off') return false;
  const found = launcherAssets(release);
  if (!found || !newer(found.version, app.getVersion())) return false;
  const portableFile = process.env.PORTABLE_EXECUTABLE_FILE;
  const asset = portableFile ? found.portable : found.setup;
  if (!asset) return false;
  const target = portableFile ? `${portableFile}.new` : path.join(app.getPath('temp'), asset.name);
  try {
    selfUpdate = { stage: 'download', percent: 0 };
    sendState();
    await download(asset.browser_download_url, target, (f) => {
      selfUpdate = { stage: 'download', percent: Math.floor(f * 100) };
      sendState();
    });
    selfUpdate = { stage: 'restart' };
    sendState();
    const q = (v) => `'${v.replace(/'/g, "''")}'`;
    const script = portableFile
      ? [
          `Wait-Process -Id ${process.ppid} -Timeout 120 -ErrorAction SilentlyContinue`,
          'Start-Sleep -Milliseconds 500',
          `Move-Item -LiteralPath ${q(target)} -Destination ${q(portableFile)} -Force`,
          `Start-Process -FilePath ${q(portableFile)}`,
        ].join('; ')
      : `Start-Process -FilePath ${q(target)} -ArgumentList '/S','--force-run' -Wait`;
    await startOutside(script);
    setTimeout(() => app.quit(), 300);
    return true;
  } catch {
    selfUpdate = null;
    fs.rmSync(target, { force: true });
    sendState();
    return false;
  }
}

async function applyUpdate() {
  const dir = findLarpDir();
  if (!dir || !update || game.phase !== 'off' || (updating && updating.stage !== 'failed')) return;
  const temp = path.join(app.getPath('temp'), `jason-larp-update-${Date.now()}`);
  try {
    updating = { stage: 'download', percent: 0 };
    sendState();
    fs.mkdirSync(temp, { recursive: true });
    const zip = path.join(temp, update.name);
    await download(update.url, zip, (f) => {
      updating = { stage: 'download', percent: Math.floor(f * 100) };
      sendState();
    });
    updating = { stage: 'extract' };
    sendState();
    await unzip(zip, path.join(temp, 'unpacked'));
    const from = path.join(temp, 'unpacked', 'Larp');
    if (!fs.existsSync(path.join(from, 'bin', 'larp.exe'))) throw new Error('no Larp\\bin\\larp.exe in the update');
    fs.cpSync(from, dir, { recursive: true, force: true });
    update = null;
    updating = null;
    readVersion(dir);
  } catch (e) {
    updating = { stage: 'failed', error: String((e && e.message) || e) };
    update = null;
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
    sendState();
  }
}

// --- saves ----------------------------------------------------------------------------------------------
// The saves AmericasLauncher offers: the zips in the saves folder of its GitHub repository
// (isaac-btw/AmericasLauncher, GPL-3.0), each holding a saves\ folder laid out as data\<title>\saves.
// Installing one keeps the folder's own saves aside the first time (saves-before-jason-larp), which
// Restore puts back.

const SAVES_API = 'https://api.github.com/repos/isaac-btw/AmericasLauncher/contents/saves';

/** The saves offered ({ name, url }), null until listed; the install under way or failed. */
let saves = null;
let saving = null;

function titleDir(dir) {
  const settings = settingsFile(dir);
  return settings ? path.dirname(settings) : path.join(dir, 'data', '7952987A');
}

const savesBackup = (dir) => path.join(titleDir(dir), 'saves-before-jason-larp');

async function listSaves() {
  try {
    const res = await fetch(SAVES_API, { headers: GITHUB });
    if (!res.ok) throw new Error(`saves: ${res.status}`);
    const files = await res.json();
    saves = files
      .filter((f) => f.type === 'file' && /\.zip$/i.test(f.name))
      // download_url leaves a name's '%' and spaces as they are ("saves/%100 Story.zip"), which a fetch reads
      // as an escape: the URL is made here from the path, each part encoded.
      .map((f) => ({
        name: f.name.replace(/\.zip$/i, ''),
        url: `https://raw.githubusercontent.com/isaac-btw/AmericasLauncher/HEAD/${f.path
          .split('/')
          .map(encodeURIComponent)
          .join('/')}`,
      }));
  } catch (e) {
    saves = [];
    saving = { stage: 'failed', error: String((e && e.message) || e) };
  }
  sendState();
}

async function installSave(name) {
  const dir = findLarpDir();
  const save = saves && saves.find((s) => s.name === name);
  if (!dir || !save || game.phase !== 'off' || (saving && saving.stage !== 'failed')) return;
  const temp = path.join(app.getPath('temp'), `jason-larp-save-${Date.now()}`);
  try {
    saving = { name, stage: 'download', percent: 0 };
    sendState();
    fs.mkdirSync(temp, { recursive: true });
    const zip = path.join(temp, 'save.zip');
    await download(save.url, zip, (f) => {
      saving = { name, stage: 'download', percent: Math.floor(f * 100) };
      sendState();
    });
    saving = { name, stage: 'extract' };
    sendState();
    await unzip(zip, path.join(temp, 'unpacked'));
    const from = path.join(temp, 'unpacked', 'saves');
    if (!fs.existsSync(from)) throw new Error('no saves folder in the zip');
    const title = titleDir(dir);
    const target = path.join(title, 'saves');
    const backup = savesBackup(dir);
    fs.mkdirSync(title, { recursive: true });
    if (!fs.existsSync(backup) && fs.existsSync(target)) fs.renameSync(target, backup);
    else fs.rmSync(target, { recursive: true, force: true });
    fs.cpSync(from, target, { recursive: true });
    writeConfig({ installedSave: { dir, name } });
    saving = null;
  } catch (e) {
    saving = { name, stage: 'failed', error: String((e && e.message) || e) };
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
    sendState();
  }
}

function restoreSaves() {
  const dir = findLarpDir();
  if (!dir || game.phase !== 'off') return;
  const backup = savesBackup(dir);
  if (!fs.existsSync(backup)) return;
  const target = path.join(titleDir(dir), 'saves');
  fs.rmSync(target, { recursive: true, force: true });
  fs.renameSync(backup, target);
  writeConfig({ installedSave: null });
  saving = null;
}

function savesState(dir) {
  const installed = readConfig().installedSave;
  return {
    list: saves ? saves.map((s) => s.name) : null,
    busy: saving,
    installed: installed && installed.dir === dir ? installed.name : null,
    backup: fs.existsSync(savesBackup(dir)),
  };
}

// --- the window ------------------------------------------------------------------------------------------

let win = null;

function sendState() {
  if (win && !win.isDestroyed()) win.webContents.send('state', state());
}

function createWindow() {
  win = new BrowserWindow({
    width: 1080,
    height: 720,
    resizable: false,
    maximizable: false,
    frame: false,
    backgroundColor: '#0c0913',
    icon: path.join(__dirname, '..', 'assets', 'icon.png'),
    title: 'Jason Larp Launcher',
    show: false,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
    },
  });
  win.loadFile(path.join(__dirname, 'renderer', 'index.html'));
  win.once('ready-to-show', () => win.show());

  // `--shot=<file.png>`: the window's picture once it has drawn, then quit (for checking the look).
  const shot = process.argv.find((a) => a.startsWith('--shot='));
  if (shot) {
    win.webContents.once('did-finish-load', () => {
      setTimeout(async () => {
        // JLL_SHOT_JS_FILE: a script run in the page first; the picture is taken when its promise ends.
        const file = process.env.JLL_SHOT_JS_FILE;
        if (file) await win.webContents.executeJavaScript(fs.readFileSync(file, 'utf8')).catch(() => {});
        const image = await win.webContents.capturePage();
        fs.writeFileSync(shot.slice('--shot='.length), image.toPNG());
        app.quit();
      }, 1500);
    });
  }
}

ipcMain.handle('state', () => state());
ipcMain.handle('set', (_e, { file, key, value }) => {
  const dir = findLarpDir();
  if (!dir) return state();
  if (file === 'options' && OPTIONS[key] && OPTIONS[key].includes(value)) {
    iniSet(path.join(dir, 'options.ini'), key, value);
  } else if (file === 'settings' && PICTURE.includes(key)) {
    const settings = settingsFile(dir);
    const at = settings && iniGet(settings, key, 'picture');
    const values = valuesOf(key, at);
    if (values && values.includes(value)) iniSet(settings, key, value, 'picture');
  }
  return state();
});
ipcMain.handle('console', (_e, which) => {
  writeConfig({ console: which === 'x' ? 'x' : 's' });
  return state();
});
ipcMain.handle('play', () => {
  launch();
  return state();
});
ipcMain.handle('stop', () => {
  stop();
  return state();
});
ipcMain.handle('choose-larp', async () => {
  const pick = await dialog.showOpenDialog(win, { properties: ['openDirectory'] });
  const dir = pick.canceled ? null : pick.filePaths[0];
  if (dir && isLarpDir(dir)) {
    writeConfig({ larpDir: dir });
    readVersion(dir);
  }
  return state();
});
ipcMain.handle('choose-game', async () => {
  await chooseGameDir();
  return state();
});
ipcMain.handle('saves-list', async () => {
  if (!saves || (saving && saving.stage === 'failed' && !saving.name)) {
    saving = null;
    await listSaves();
  }
  return state();
});
ipcMain.handle('save-install', (_e, name) => {
  installSave(name);
  return state();
});
ipcMain.handle('save-restore', () => {
  restoreSaves();
  return state();
});
ipcMain.handle('update', () => {
  applyUpdate();
  return state();
});
ipcMain.handle('install', () => {
  installLarp();
  return state();
});
ipcMain.handle('choose-install', async () => {
  const pick = await dialog.showOpenDialog(win, { properties: ['openDirectory', 'createDirectory'] });
  if (!pick.canceled) writeConfig({ installBase: pick.filePaths[0] });
  return state();
});
ipcMain.handle('open', (_e, what) => {
  const dir = findLarpDir();
  if (what === 'releases') return shell.openExternal(RELEASES);
  if (!dir) return null;
  if (what === 'folder') return shell.openPath(dir);
  if (what === 'log') {
    const log = path.join(dir, 'logs', 'play.log');
    return shell.openPath(fs.existsSync(log) ? log : path.join(dir, 'logs'));
  }
  return null;
});
ipcMain.handle('window', (_e, action) => {
  if (action === 'minimize') win.minimize();
  if (action === 'close') win.close();
});

app.whenReady().then(() => {
  // `--update=<Larp folder>`: update that folder if jason-larp has a newer release, without a window.
  const only = process.argv.find((a) => a.startsWith('--update='));
  if (only) {
    writeConfig({ larpDir: only.slice('--update='.length) });
    checkUpdate()
      .then(() => {
        console.log(update ? `update to ${update.tag}` : 'up to date');
        return update ? applyUpdate() : null;
      })
      .then(() => console.log(updating ? `failed: ${updating.error}` : `release ${installedRelease(findLarpDir())}`))
      .finally(() => app.quit());
    return;
  }
  // `--install-to=<folder>`: Download Jason Larp into that folder without a window, then quit.
  const into = process.argv.find((a) => a.startsWith('--install-to='));
  if (into) {
    installLarp(into.slice('--install-to='.length))
      .then((dir) => console.log(`installed: ${dir}`))
      .catch((e) => console.log(`failed: ${e.message || e}`))
      .finally(() => app.quit());
    return;
  }
  const dir = findLarpDir();
  if (dir) readVersion(dir);
  createWindow();
  setInterval(watch, 2000);
  watch();
  checkUpdate();
  setInterval(checkUpdate, 30 * 60 * 1000);
});

app.on('window-all-closed', () => app.quit());
