// Makes assets/icon.png and build/icon.png (512 x 512): the logo on a dark rounded square, drawn by
// Chromium from tools/icon.html. Run with `npx electron tools/make-icon.js`.
const { app, BrowserWindow } = require('electron');
const path = require('node:path');
const fs = require('node:fs');

app.disableHardwareAcceleration();
app.whenReady().then(async () => {
  const win = new BrowserWindow({
    width: 512,
    height: 512,
    show: false,
    frame: false,
    transparent: true,
    useContentSize: true,
    webPreferences: { offscreen: true },
  });
  await win.loadFile(path.join(__dirname, 'icon.html'));
  await new Promise((r) => setTimeout(r, 600));
  const png = (await win.webContents.capturePage({ x: 0, y: 0, width: 512, height: 512 })).toPNG();
  for (const dir of ['assets', 'build']) {
    fs.mkdirSync(path.join(__dirname, '..', dir), { recursive: true });
    fs.writeFileSync(path.join(__dirname, '..', dir, 'icon.png'), png);
  }
  console.log('icon.png', png.length);
  app.quit();
});
