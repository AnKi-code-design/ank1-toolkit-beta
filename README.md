# Ank1 Toolkit Beta

The free edition of [Ank1 Toolkit](https://ank1toolkit.net): Windows 10/11 tweaks you can undo, in one small app.
No installer, no ads.

## Get it

In PowerShell:

```powershell
irm https://ank1toolkit.net/run | iex
```

Sign in with a free account on the website and it starts. Or download `Ank1 Toolkit Beta.exe` from the
[latest release](../../releases/latest). It asks for administrator rights at start-up because tweaks change system
settings.

## What's inside

- **20 tweaks** across 10 categories, for example: Copilot and web search in Start off, the classic right-click menu,
  file extensions, Game Mode, hardware-accelerated GPU scheduling, a high-performance power plan, mouse acceleration
  off, Nagle off.
- **System page**: CPU, memory, GPU, motherboard, storage, displays and network, with a one-click "copy specs".
- **160+ Windows commands**: built-in tools and settings pages, searchable.
- **Safe**: every tweak shows whether it is applied, a restore point is made before changes, and every change can be
  undone.

## More

| | Beta (free) | Toolkit | Pro |
|---|---|---|---|
| Tweaks | 20 | 100 | 210 |
| Windows commands | 160+ | 200 | 300 |
| Tools | none | Startup, Uninstaller | all 14 |

The plans are at **https://ank1toolkit.net**.

## Read the code

Every line of the Beta is in this repository: the app is written in Rust (`src/`), the window shows `ui.html`, and
the tweaks it can apply are listed in `data/tweaks.json` with the exact registry keys and commands each one changes.

Antivirus programs sometimes flag tools like this: it changes Windows settings, edits the registry, stops services
and asks for administrator rights, which is what malware does too. Some vendors' AI scanners guess from that alone.
Nothing here downloads hidden code, hides itself or sends your data anywhere; read it and see.

Build it yourself (Rust MSVC toolchain + Visual Studio Build Tools with the C++ workload):

```powershell
cargo build --release
```

The source is here to read and to build for yourself; it is not licensed for redistribution.
