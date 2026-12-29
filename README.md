# Blood Browser engine, built for Windows

This repository only holds a GitHub Actions workflow. It builds an unmodified release of [Blood Browser](https://github.com/context-dot-dev/blood-browser) (version 0.1.12) for 64-bit Windows and runs that project's own smoke test on the result.

It is not affiliated with Blood Browser. For normal use, get the official program from [their releases](https://github.com/context-dot-dev/blood-browser/releases).

To build: **Actions** > **Build engine for Windows** > **Run workflow**. The program is attached to the finished run for 30 days, with its checksum and licence.

Every version is pinned: the engine's commit, the Blood compiler's installer, and each action.

Blood Browser is under the MIT licence, copyright Context.dev and Blood Browser contributors.

## Live page

`livepage/` is a small Blood program that keeps one page of the engine alive for a browser window. It takes mouse, keyboard and navigation messages over standard input, and paints into memory it shares with the window. `livepage/wire.blood` describes the messages. The "Build live page for Windows" workflow builds it.

This build changes the engine: `patches/` holds each change. The other workflow builds the engine unmodified.

"Measure live pages on Windows" shows where the memory of ten live pages goes (`tools/measure.py`).

Parts of it follow Blood Browser's own remote control (`pkg/app/cdp_*.blood`), which has the MIT licence.
