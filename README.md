# Blood Browser engine, built for Windows

This repository only holds a GitHub Actions workflow. It builds an unmodified release of [Blood Browser](https://github.com/context-dot-dev/blood-browser) (version 0.1.12) for 64-bit Windows and runs that project's own smoke test on the result.

It is not affiliated with Blood Browser. For normal use, get the official program from [their releases](https://github.com/context-dot-dev/blood-browser/releases).

To build: **Actions** > **Build engine for Windows** > **Run workflow**. The program is attached to the finished run for 30 days, with its checksum and licence.

Every version is pinned: the engine's commit, the Blood compiler's installer, and each action.

Blood Browser is under the MIT licence, copyright Context.dev and Blood Browser contributors.

## Live page

`livepage/` is a small Blood program that keeps one page of the engine alive for a browser window. It takes mouse, keyboard and navigation messages over standard input, and paints into memory it shares with the window. `livepage/wire.blood` describes the messages. The "Build live page for Windows" workflow builds it.

This build changes the engine: `patches/` holds each change. The other workflow builds the engine unmodified.

The live page is compiled with whole-program optimisation and a recording of what the engine runs most (`tuning/`). To make a new recording: compile the pieces in a run's `livepage-ir` with `-fprofile-generate`, link them with LLVM's profile runtime and `tuning/saver.c`, open some pages, and merge the files with `llvm-profdata`. An old recording keeps working: functions that changed are compiled without it.

"Measure live pages on Windows" shows where the memory of ten live pages goes (`tools/measure.py`).

Parts of it follow Blood Browser's own remote control (`pkg/app/cdp_*.blood`), which has the MIT licence. Others follow Bloodscape, see `NOTICE.txt`.

The live page is built from a later commit of the engine, which the workflow pins, with Blood 0.0.30.

`livepage network` does the network for many pages: connections, cookies and fonts. Such a page has two pipes to it and needs nothing else, so it can run in a cage. `cage/` is that cage for Windows with tests that try to get out ("Test the cage on Windows"). It is not a boundary between sites: a page can ask the network process for any address.
