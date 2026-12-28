# Developing Guild beside the Guild you work in

Guild can be developed in Guild. What follows is how, so that the window being
worked in and the window being worked on do not get in each other's way.

## Two windows

**The Guild you work in** is `/Applications/Guild.app`, and it runs
**releases**: nightlies cut from `main`. Two recipes put a build there.

`just release` — **what the Update button offers**:

- refuses anything but `main`, a tree with uncommitted changes to tracked
  files, and a `CHANGELOG.md` whose `## [Unreleased]` has no entry — all
  three before `just check`;
- runs `just check` (its log in `target/release-check.log`), then names
  the release `nightly-<date>` — `nightly-<date>-<short hash>` when a
  tag or a heading of `CHANGELOG.md` has that day already — cuts
  `Unreleased` into it, commits `CHANGELOG.md` alone as
  `Release <name>`, and tags that commit;
- runs `just bundle`, which writes the commit, the tag and the build time
  into `Guild.app/Contents/Resources`, with the swap helper and
  `CHANGELOG.md` beside them;
- **while the installed Guild runs**, stages the bundle in
  `~/.config/guild/update/Guild.app` (the state folder, by the rule
  `GUILD_STATE_DIR` and `XDG_CONFIG_HOME` follow — the recipe prints
  where), and the **Update** pill appears right after Back and Forward
  within a few seconds; **with none running**, swaps it into
  `/Applications`;
- **never pushes**: it prints `git push origin main <name>` for you.

### A nightly built on GitHub

The `bundle.yml` workflow automatically builds a pushed `nightly-*` tag reachable
from `main`. It runs `just bundle` on an Apple Silicon macOS runner, verifies
the ad-hoc signature and embedded commit/tag, and retains a ZIP, SHA-256 checksum
and `build-info.txt` for seven days. `just bundle` uses Cargo.lock unchanged.
The job is limited to thirty minutes, since a build without the Rust cache runs past ten. Optional manual recovery via
`workflow_dispatch` runs the workflow from main and checks out the selected
immutable tag, so a packaging-only correction does not require moving a release tag.

For a cloud release, run `just check` on clean main, then use the same
`guild-release check/name/cut` commands as `just release`. Commit
CHANGELOG.md alone, tag that commit, push main and the exact tag, and wait for
the automatically triggered build; do not also dispatch it manually. For
optional manual recovery, use
`gh workflow run bundle.yml --ref main -f tag=<nightly-tag>`. After successful
completion, download the artifact, verify its checksum and bundle, and publish
it as a GitHub prerelease using the existing tag. `docs/updates/owner-guide.md`
covers the signed update channel.

`build-info.txt` measures compilation plus app assembly. GitHub's job duration
also includes runner setup, cache handling and artifact upload. Record whether
the release cache was cold; debug/test CI duration does not predict this build.
The ZIP is for arm64, not Intel/universal. It is ad-hoc signed, not Developer ID
signed or notarized. This path does not install on the developer's Mac or stage
Guild's local Update button; `just release` retains that local behavior.

`just install` — **a dev build**, a branch being tried: the clean tree,
`just check`, a `dogfood-<date>` tag (local, never pushed), the bundle,
the swap into `/Applications`. **It refuses while the installed Guild
runs**, first thing, before the check and the tag: a dev build is never
offered to the Update button, so there is nothing to stage it for. Quit
Guild, or release `main`.

**Update** is offered for a `nightly-*` build built later than the one
running. Hovering it shows what that release brings since yours, grouped
as the changelog groups it. A click asks what `cmd-q` asks — unsaved
files, live Claude Code tabs — and *Cancel* leaves everything as it was;
a yes copies the staged bundle aside, starts the helper the running
bundle carries, and quits; the helper swaps the bundle in and opens it,
and the new Guild shows **What's new** once. The window never builds
itself (decision 44). ***Guild → Update Guild…*** does the same,
and says so when nothing newer is staged. Which build is running is in
***Guild → About Guild***. What the helper did is in
`$TMPDIR/guild-update.log`.

**What a release says comes from the branches.** A change you would
notice adds its line under `## [Unreleased]` in `CHANGELOG.md` in its own
branch, before it is merged (`AGENTS.md`); a release only renames the
section.

To go back, build the selected nightly with `just bundle` in a separate
checkout, or use its verified release artifact. Keep the old bundle away
from the destination until it has been built and verified. Quit Guild, then
run the **current**, lock-aware replacement helper, not the old checkout's
`just install`:

```bash
"/path/to/current/Guild.app/Contents/MacOS/guild-desktop" --guild-legacy-swap \
  "/path/to/separate/verified/Guild.app" "/Applications/Guild.app"
```

The helper consumes the staged bundle on success; use a copy if you need to
keep it. Replacement defers while a server owns that installation or its
cleanup cannot be verified. Do not bypass the lock or remove its witnesses.
After an unclean exit with a valid witness for the current boot, restart
macOS and retry; an unreadable witness still requires recovery.

## The Guild being developed

**The Guild being developed** is `just desktop-dev <dir>`: a debug build,
with its state under `~/.config/guild-dev` (`GUILD_STATE_DIR`), started in
`<dir>`. Two things keep it apart from the one you work in:

- **Its own state directory.** Not `XDG_CONFIG_HOME`, which every session
  the window starts inherits, and git reads its global ignore file from
  under it.
- **Never the same project root.** A project's state is
  `<root>/.guild/state.json`, and two windows on one root write each
  other's tabs away. The recipe refuses this checkout; a worktree the
  installed Guild has open is the same mistake and the recipe cannot see
  it. Open a fixture, or a worktree nothing else has open.

For a dev window that must leave global harness integrations untouched, set
`GUILD_NO_GLOBAL_HOOKS=1`. Guild then skips registering Codex hooks and
installing the OpenCode status plugin. Its local socket and per-session Claude
hooks still work. Keep the real login shell and PATH so installed harnesses
remain available; do not isolate the window by replacing `XDG_CONFIG_HOME`.

When starting a separate dev window from a harness, remove `NO_COLOR` and
inherited Guild launch variables from the **child** environment. Do not edit
the calling session's environment. Terminal color capability is still set by
the native emulator.

`guild-desktop` opens the window; it refuses command arguments before startup.
Use its sibling `target/debug/guild` for `instructions`, `status` and `review`.
The launch selects the owner, not the path to the binary: `GUILD_SOCKET` in
Standalone, `GUILD_SERVER_ROUTE` in Experimental server mode. Ordinary Guild
sessions can launch explicitly authorized manual reviews
of prepared changes in their own checkout, retaining verified observation
ownership. Assigned builders continue to use their registered begin/ready task;
manual review does not refresh their allowance or create a late baseline.

## Codex provenance

Guild pins its session and socket variables in the launched Codex process’s `shell_environment_policy.set`, so resumed shell tools receive the same provenance as the TUI. This is a per-run CLI override, not a global config edit. An explicit user include-only filter can still exclude those variables; do not bypass that policy or remove the session variable to launch as an external operator.

## Isolated native trials

### Experimental server: agent menu and restart

Build the adjacent debug binaries in the task checkout. Use a new fixture home
and project. Guild checks the login shell's PATH first. On macOS `/bin/sh -lic`
can put Homebrew ahead of the stand-ins even with a private HOME. Use a shell
without startup files and verify all four paths before **each** launch.

```sh
cargo build --locked -p guild-desktop -p guild-server -p guild-cli -p guild-ide
repo="$PWD"
trial=$(mktemp -d /tmp/gld-012-menu.XXXXXXXX) || exit 1
mkdir -m 700 "$trial/bin" "$trial/home" "$trial/project" "$trial/state"
touch "$trial/project/.owned-gld-012-fixture"
printf 'experimental-server\n' > "$trial/state/experimental-server"
printf '%s\n' '#!/bin/sh' 'exec /bin/bash --noprofile --norc "$@"' > "$trial/shell"
chmod 700 "$trial/shell"
for harness in claude codex opencode pi; do
  install -m 700 "$repo/crates/desktop/tests/fixtures/server-harness.py" "$trial/bin/$harness"
done
run_gld012() (
  set -e
  cd "$trial/project"
  export HOME="$trial/home" ZDOTDIR="$trial/home" SHELL="$trial/shell"
  export PATH="$trial/bin:/usr/bin:/bin:/usr/sbin:/sbin"
  env -i HOME="$HOME" ZDOTDIR="$ZDOTDIR" USER="$USER" SHELL="$SHELL" PATH="$PATH" \
    "$SHELL" -l -i -c '
      printf "Login PATH: %s\n" "$PATH"
      test "${PATH%%:*}" = "$1" || exit 1
      for h in claude codex opencode pi; do
        test -x "$1/$h" && test "$(command -v "$h")" = "$1/$h" || exit 1
        cmp "$2" "$1/$h" || exit 1
      done
    ' check "$trial/bin" "$repo/crates/desktop/tests/fixtures/server-harness.py" </dev/null || exit 1
  exec env -i HOME="$HOME" ZDOTDIR="$ZDOTDIR" USER="$USER" SHELL="$SHELL" PATH="$PATH" \
    CODEX_HOME="$trial/home/.codex" GUILD_STATE_DIR="$trial/state" \
    GUILD_NO_GLOBAL_HOOKS=1 "$repo/target/debug/guild-desktop"
)
run_gld012 &
```

Do not pass inherited `GUILD_SOCKET`, `GUILD_SERVER_ROUTE`, `GUILD_RUNTIME`,
`GUILD_SESSION` or `GUILD_HOOK_SOCKET` to Desktop or the server. Do not copy
any of them to the test clients. Run the sibling `guild` from inside each
stand-in or its login shell, with the environment the launch actually got.
Standalone supplies the window socket. Server supplies a per-terminal route;
the managed hook socket is not a command socket. Do not print, persist or
share the route. A stale or mismatched selector is a refusal, not a reason
for the test to export a replacement.

If the fixture project is not already open, open `$trial/project` with Open
Folder. Open **Claude Code, Codex, OpenCode and Pi** individually from the tab
launcher's `+` menu. Each must display a `GLD-012` line with its own PID and
conversation. Send a marker from each terminal and confirm that terminal
replies. Save the four witnesses and record the server PID before quitting:

```sh
for witness in "$trial/project"/.gld012-*.json; do
  printf '%s\n' "$witness"; python3 -I -m json.tool "$witness"
done
ps -axo pid=,command= | grep '[g]uild-server --state-dir' | grep -F "$trial/state"
```

Use **Cmd+Q**, not Close Tab. Relaunch with `run_gld012 &` within 60 seconds.
Without opening new agent tabs, find all four original tabs and send a second
marker in each. Require the same server PID, the same four agent PIDs and
conversation IDs, retained first output and new replies. A socket/PTY test is
not evidence that the native menu or Cmd+Q delivered these gestures. This
fixture does not qualify any real CLI. At the end, close the fixture tabs and
quit its Desktop; leave the user's other windows and processes alone.

### Experimental server: menu and lifetime

Use `just bundle` for signature checks. Do not run the production window
against a personal login for an offline trial: a private HOME alone does not
isolate Keychain. Build `cargo build --locked -p guild-desktop --features
native-policy-probe --example session-server-preview`. In a disposable **copy**
of the signed bundle, replace only `Contents/MacOS/guild-desktop` with this
example, sign the copy ad hoc and verify it with `codesign --verify --deep
--strict`. Keep the server, IDE and menu siblings and both declarations. Never
replace a running app or an installed copy.

Use a fresh canonical state directory under `/private/tmp`, with `fixture/`,
`home/`, `zdot/` and a private `bin/` containing the four verified stand-ins
above. Set `experimental-server` to `experimental-server` plus a newline,
`.owned-session-server-preview` to `Guild isolated session server preview`
plus a newline, and create empty `manual-menu` and
`fixture/.owned-gld-012-fixture` files. Start the example directly from
`fixture/` with `env -i`, private HOME (`state/home`), CODEX_HOME, ZDOTDIR,
`SHELL=/bin/sh`, `GUILD_STATE_DIR`, `GUILD_NO_GLOBAL_HOOKS=1`, USER and
`PATH=state/bin:/usr/bin:/bin:/usr/sbin:/sbin` (absolute paths). This manual
trial does not start login PATH discovery. Check all four inherited commands
resolve to the fixture scripts. The same diagnostic entry handles menu Open;
it does not start Usage, update polling, screen capture or input automation.
Use only the fixture project and no real agents. Manual mode starts the watch
clock at window creation for activation and quit, independently of first paint.

For a check of the menu data **without opening a window or creating a status
item**, run the following in an isolated shell with a fresh private HOME. The
export reads the checkout's theme files only. The test builds native menus
and decodes the marks in memory, not the interactive Stop panel.

```bash
set -eo pipefail
python3 -I scripts/penpot-tokens.py . | python3 -I scripts/session-menu-assets.py > "$HOME/MenuAssets.swift"
cp crates/desktop/src/system/session_menu.swift "$HOME/main.swift"
xcrun --no-cache swiftc -warnings-as-errors -D MENU_PREVIEW -target arm64-apple-macos13.0 \
  "$HOME/main.swift" "$HOME/MenuAssets.swift" -o "$HOME/menu-check"
"$HOME/menu-check" "$(uuidgen)" unused "$$"
true  # Keep the shell alive as the expected parent.
```

In the trial window, check Terminal settings, Apply/Enter and Escape, then
choose Never. Compare the menu tooltip's boot prefix, the server PID and the
stand-in witnesses before and after minimizing, Open, Cmd+Q and Open again.
Keep a second agent working between Stop and confirmation to exercise the
changed list. Stop only the matching trial server. For the separate headless
power test run `cargo test -p guild-server --test control only_working_agents
-- --ignored --nocapture` in an isolated environment. It reads `pmset` only.

### Common command API: Standalone and Experimental server

Use the diagnostic `session-server-preview` build and the private `env -i`
layout of the menu and lifetime trial above. Use **separate** fresh 0700 state
roots under `/private/tmp` for each backend. Put the example and its matching
`guild`, `guild-server` and `guild-ide` siblings in `state/bin`. Verify the four
harnesses there are executable fixture scripts, not links to installed tools.
Initialize `fixture/` as a local Git repository with a first commit including
`.owned-gld-012-fixture`. Keep `manual-menu` and the preview ownership marker,
add an empty `api-trial` marker and omit `experimental-server` for Standalone.

Start in `fixture/`. The diagnostic window enables workflows for the trial
and opens a shell and a Claude stand-in once the project and backend are
ready. On relaunch it restores the saved layout instead. Use a private shell
profile and a stand-in that call the sibling CLI themselves; the menu echo
fixture alone does not drive commands. Record PIDs and results, not launch
credentials. Check `status --json` in both processes and have the agent run
session new/resume, wait/send/stop, worktree creation with a task, terminal
jobs and workflow start/status. Keep provider calls disabled.

Create `finish-<preview PID>` in that state to quit only this window (automatic
quit after 150 seconds). With Server, check runtime reads and fresh window
refusals before relaunching within idle grace. Require the original processes,
the same workflow run on an exact retry and a working new window command.
This checks the command path, not menu gestures, signing or live providers.

### Compact controls

The `tooltip-preview` example (feature `native-preview`) uses the production
Root with Diagnostic integration policy. It never polls providers or Keychain,
installs hooks or starts language servers. Use task-owned absolute state with
`.owned-tooltip-preview` containing `Guild isolated tooltip preview\n` and a
`fixture/` project containing `.owned-tooltip-fixture`. Run:

```sh
env -u NO_COLOR GUILD_NO_GLOBAL_HOOKS=1 GUILD_STATE_DIR=/absolute/task/state \
  GIT_CEILING_DIRECTORIES=/absolute/task/state \
  cargo run -p guild-desktop --features native-preview --example tooltip-preview
```

The title is **Guild UI Tooltip Trial**. Hover Open In (label only), Workspaces
(current shortcut), footer tools and panel header buttons. Compare heights,
outline, delay and content widths; move between adjacent controls, open/dismiss
a menu, toggle panels and resize the window. This is an isolated manual preview,
not visual acceptance evidence. Do not launch harnesses or browse user projects
from this fixture.

### Interface scale

`cargo run -p guild-desktop --features native-preview --example scale-audit-preview`
uses the same absolute, marked state and fixture directories as `tooltip-preview`
(`.owned-tooltip-preview` and `fixture/.owned-tooltip-fixture`), with
`GUILD_NO_GLOBAL_HOOKS=1`. It opens `fixture/example.rs`, searches the fixture for
`needle`, and supplies a missing-server status without starting an LSP. Keep all
files task-owned. If the fixture is under an ignored task directory, give its
own `.ignore` the explicit `!**` rule, or the real Search walker correctly finds
nothing. Put interface size, theme and language in that state's `settings.json`.

`GUILD_SCALE_SCENE=terminal` opens the real Terminal settings section.
`GUILD_SCALE_PHYSICAL=1` adds a 100-pixel pane using the real terminal renderer
and a short `/usr/bin/printf` process: no shell startup files or provider. Use
12.5 as the terminal setting for the sample's labelled physical comparison.
Only Search is explicitly polled in this diagnostic Root; its normal external
integration polling remains disabled. Capture and input must target only the
process returned by this launch.

### Git rows and identifier occurrences

`cargo build -p guild-desktop --features native-preview --example tree-occurrences-preview`
builds a diagnostic production Root for a marked task-owned fixture, using the
same `.owned-tooltip-preview`, `fixture/.owned-tooltip-fixture`, absolute state
and disabled-global-hooks requirements above. The fixture must have at least one
Git commit and `example.rs`. Git status, log and commit files are read before the
event loop. Explorer, Commit, Git Log and the Push window then use those snapshots;
`GUILD_TREE_SCENE=log` opens a taller Git Log; `GUILD_TREE_SCENE=push` seeds
the Push window after its normal read reset. Push has no remote/destination. Normal file editing and local Find remain live,
without providers, global hooks or language servers. Never point it at user data.
The title is **Guild Tree Occurrences Trial**; target its launch process only.

The same Root trial supports `GUILD_TREE_SCENE=commit`, `diff`, `unified`,
`diff-window`, `proposal`, `restored-annotate`, `search`, `find`, `find-popup`,
`everywhere`, `readonly`, `inline` and `markdown`. These use the production hosts,
including the real Find Usages list and its side preview. `find` supplies a local
references answer for `total`; it starts no language server. `proposal` uses
`fixture/proposed.rs` against `example.rs`, without an IDE connection or parked
apply request; leave Apply/Refuse untouched. `readonly` registers `fixture/library`
and opens `library.rs`; `markdown` opens `notes.md` in Split. Annotate and inline
blame use the Git blame captured before startup. Only local diff/search/preview
publication is polled. Popups still accept their normal query and gestures.
Capture the Push and DiffWindow satellites by both launch process and native title,
since the larger parent window belongs to that same process. A rendered screenshot
is evidence only after inspecting the actual source, selection and backgrounds;
a library editor must accept caret placement, selection and Copy while rejecting
typing, paste and deletion; sharing FileTab's occurrence owner alone is not
evidence of the actual gesture.

`GUILD_TREE_SCENE=git-markers` uses the ordinary project FileTab and adds F8 only
as a diagnostic alias for the existing production SaveFile action. This makes a
save capture independent of the machine's native keyboard layout. It adds no
product action or shortcut. Edit the owned source normally, inspect the unsaved
markers, press F8, and verify both disk bytes and the unchanged HEAD markers.
The existing `inline` and `markdown` scenes exercise the same gutter with blame
and wrapped Markdown Source; the rich Preview must show no Git marker lane.
The same scene also aliases F6/F7 to the existing component Undo/Redo actions.
These diagnostic-only keys avoid unreliable external Cmd-modifier injection when
proving a single rollback transaction. They add no product shortcut or alternate
edit implementation.

For the same marked occurrence trial, `GUILD_TREE_SCENE=annotate` reads
`fixture/dense.js` before the event loop and shows it through the production
standalone AnnotateTab. The supplied file is one blame line in this diagnostic
fixture; use a dense single JavaScript line to exercise full-line syntax
preparation before clicking any identifier. It creates no production Root,
provider, hook or language server. The same title and process isolation rules
apply.

Set `GUILD_PREVIEW_BACKGROUND=1` for that example to show its window without
activating it or taking the keyboard focus. A background capture alone
is not proof of gesture delivery: process-directed CG events can be ignored
without a key native window. Verify a driver targets the owned native window;
if it requires frontmost activation, pause concurrent typing rather than
posting global events while someone is working.
