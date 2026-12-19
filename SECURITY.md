# Security

## Is it safe?

Ank1 Toolkit changes Windows settings, the registry and services, and asks for administrator rights, because that is
what a tweak tool does. It does **not** download or run hidden code, hide itself, start with Windows on its own, or send
your data anywhere. Every change it makes is listed in `data/tweaks.json` and can be undone in the app.

Don't take our word for it:

1. **Read the code.** Everything the Beta does is in this repository (`src/` and `ui.html`).
2. **Check your download.** Every [release](../../releases) lists the SHA-256 of its exe. In PowerShell:
   `Get-FileHash ".\Ank1 Toolkit Beta.exe"` must show the same value.
3. **Scan it yourself** on https://www.virustotal.com. A few scanners that guess with AI (names ending in `!ml`,
   "Static AI", "ml.score") can flag new, unsigned Windows tools; most scanners find nothing. Those false alarms are
   reported to the vendors.
4. **Build it yourself** with `cargo build --release` and compare.

GitHub's dependency alerts, automatic security fixes and secret scanning are switched on for this repository.

## Reporting a problem

Found something that looks wrong or unsafe? Email the address on https://ank1toolkit.net (footer) or open an issue
here. Please don't post working exploits publicly; you'll get an answer within a few days.
