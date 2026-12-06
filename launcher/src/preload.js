// What the page may ask of the main process, and nothing else.
const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('launcher', {
  state: () => ipcRenderer.invoke('state'),
  set: (file, key, value) => ipcRenderer.invoke('set', { file, key, value }),
  setConsole: (which) => ipcRenderer.invoke('console', which),
  play: () => ipcRenderer.invoke('play'),
  stop: () => ipcRenderer.invoke('stop'),
  chooseLarp: () => ipcRenderer.invoke('choose-larp'),
  chooseGame: () => ipcRenderer.invoke('choose-game'),
  install: () => ipcRenderer.invoke('install'),
  update: () => ipcRenderer.invoke('update'),
  savesList: () => ipcRenderer.invoke('saves-list'),
  installSave: (name) => ipcRenderer.invoke('save-install', name),
  restoreSaves: () => ipcRenderer.invoke('save-restore'),
  chooseInstall: () => ipcRenderer.invoke('choose-install'),
  open: (what) => ipcRenderer.invoke('open', what),
  window: (action) => ipcRenderer.invoke('window', action),
  onState: (callback) => ipcRenderer.on('state', (_event, state) => callback(state)),
});
