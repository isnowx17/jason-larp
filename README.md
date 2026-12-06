# jason-larp

A fork of [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp), the community fork of larp, which
is based on [VIctory](https://github.com/Marvisak/VIctory): a compatibility layer that runs an Xbox Series
title natively on Windows from files the user supplies.

**This repository contains no game files, code or assets.** You need your own copy of the game. It is not
affiliated with or endorsed by the game's developer or publisher.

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
