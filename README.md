# jason-larp

A fork of [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp), the community fork of larp, which
is based on [VIctory](https://github.com/Marvisak/VIctory): a compatibility layer that runs an Xbox Series
title natively on Windows from files the user supplies.

**This repository contains no game files, code or assets.** You need your own copy of the game. It is not
affiliated with or endorsed by the game's developer or publisher.

## Changes from gamingwithhomie/larp

| Area | Change |
|---|---|
| Button prompts | `LARP_PROMPTS=auto` shows keyboard key caps unless a PlayStation pad is connected or `LARP_CONTROLS=pad` is set. A connected XInput pad alone (Steam Input, remappers, wireless dongles) no longer switches to Xbox icons. `LARP_PROMPTS=xbox` keeps them. |
| First start | The game gets its input once the compute pipelines are made, not the whole queue; graphics and mesh pipelines are made in the background while you play (`LARP_FAST_START=0` turns this off). |
| Tiled shadows | The tiled sun and hair shadow programs (`CS_ShadowRenderTiled*`) translate exactly on 32-lane hosts (NVIDIA), in place of forms where each half of a console wave decided on its own and drew 16 x 16 blocks. From [gamingwithhomie/larp#432](https://github.com/gamingwithhomie/larp/pull/432) by brunofgmag. |
| Water tiles | From gamingwithhomie/larp#1090 by brunofgmag: a replacement for the water tile generator (`CS_TransmissionVolumetrics_GenerateTiles`, `1aa247ed3653b616`), whose translation let tiles take each other's list slots on 32-lane hosts. Water near local lights (the shore, piers, boats' lights) rendered dark in blocks of tiles. |
| Shadow and lighting programs | 17 more console wave64 programs translate exactly on 32-lane hosts (`by_hash` rules): the shadow mask, shadow ray and shadow denoise programs, the deferred fallbacks, gathers and resolves of the lighting, the light clustering and the entity fire resolves. Their forms had each half of a console wave take its own masks and lane reads: tile-shaped shadow errors, halos around edges, and loops over the union of the lanes' masks that took only half the wave's union. |
| Pipeline hitches | Graphics pipelines are made ahead of their first draw along the order the last run first drew them in (`LARP_FOLLOW_PIPELINES`), by the workers and from their blobs, in place of one at a time on the drawing thread (where a creation from a blob took up to 1.7 s on an RTX 4090 Laptop). Every 10 s in play `play.log` says how long draws waited for pipelines and where the time went (blob read, creation from the blob, compile). gamingwithhomie/larp v1.1.11's `LARP_KEEP_DRAWN_PIPELINES` (every pipeline an earlier run drew, kept from the start) is off unless set. |
| Pipeline log | Every 10 s while pipelines are queued, `play.log` says how many were made and where the time went (shader translation or the driver's compile), and names makes over 10 s. |

## Building

Windows 10/11 with the Visual Studio C++ build tools and [rustup](https://rustup.rs). The toolchain is
pinned in `rust-toolchain.toml` and installed on the first build.

```pwsh
cargo build --release -p larp
```

The program is `target\release\larp.exe`.

## Installing over an existing Larp folder

Each [release](https://github.com/isnowx17/jason-larp/releases) has an update zip
(`jason-larp-v<version>-windows-nvidia-UPDATE.zip`): extract it over a working Larp folder (a
gamingwithhomie/larp release, or AmericasLauncher's `%LOCALAPPDATA%\CNF-Larp`). It replaces `bin\larp.exe` and
`bin\shader-replace`; keep the old `bin\larp.exe` to go back. From a build: copy `target\release\larp.exe` and
`target\shader-replace` there the same way.

The version is at the top of `play.log` (`larp jason-larp v0.1`).

## Launcher

`launcher/` is Jason Larp Launcher, an Electron app for a Larp folder (`%LOCALAPPDATA%\CNF-Larp` is found by
itself; another folder can be chosen): it starts the game through `bin\launch.ps1` as Series S or Series X,
sets the options the game starts with (`options.ini`) and the layer's picture settings
(`data\<title>\settings.ini`) without touching their comments, and follows the game (starting, pipelines
being prepared, playing). Without a Larp folder it offers Download Jason Larp (the community package with
jason-larp's update over it); with an older jason-larp release, Update; at start it updates itself when the
latest release carries a newer launcher. Its Saves tab installs the saves AmericasLauncher offers (the
`saves` folder of isaac-btw/AmericasLauncher) and puts your own save back with Restore.

```pwsh
cd launcher
npm install
npm start          # run it
npm run dist       # dist\JasonLarpLauncher-<version>-portable.exe and an installer
```

## Documentation

The guides in [`docs/`](docs/) come from gamingwithhomie/larp and apply to this fork:
[setup](docs/setup-and-quickstart.md), [controls](docs/controls-and-input.md),
[environment variables](docs/environment-variables.md),
[troubleshooting](docs/troubleshooting-and-crashes.md), [FAQ](docs/faq.md).

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). Upstream history and authorship are kept in this repository's
git history.
