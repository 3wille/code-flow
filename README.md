# Code Flow

Code Flow is a native Rust and GTK 3 desktop app for reviewing Git branches and pull requests on Windows, macOS and Linux. Open a review to see its overview, then choose **Open diff map** to explore the patches. The source-evidence flow viewer is available separately.

## Run

Install a current stable Rust toolchain, Git, and the GitHub CLI. The default review repository is `plancraft/plancraft`. Its dedicated local clone lives at `~/plancraft-review`. If that clone already exists, reuse it.

```sh
# macOS with Homebrew
brew install gtk+3 pkg-config gh node

# Debian / Ubuntu / Pop!_OS
sudo apt install build-essential pkg-config libgtk-3-dev git gh nodejs

# One-time setup for a new review checkout
gh auth login
gh repo clone plancraft/plancraft "$HOME/plancraft-review" -- --filter=blob:none

# Run from this source checkout
cargo run --locked --release
```

On macOS, install **Code Flow** in your Applications folder and open it from Finder or the Dock.

```sh
./install-macos.sh
open "$HOME/Applications/Code Flow.app"
```

On Linux, run `./install-linux.sh` and choose **Code Flow** in the application menu. The installer adds `code-flow` to `~/.local/bin` and installs a desktop entry and icon. Both installers copy a release binary and capture the installing shell’s command search path and Pi settings directory. Install Zed’s `zed` command for source links and sign in to `pi` to use Ask Pi.

### Run Map + Code alongside the regular release

Point `CODE_FLOW_REVIEW_ROOT` at a separate review clone and set a separate `XDG_STATE_HOME` before installing the preview. Keep your existing `PI_CODING_AGENT_DIR` so both applications use the same Pi defaults.

- On Linux, set `CODE_FLOW_DESKTOP_ID=code-flow-map-and-code`, `CODE_FLOW_DESKTOP_NAME='Code Flow Map + Code'` and `CODE_FLOW_WINDOW_TITLE='Code Flow — Map + Code'`, then run `./install-linux.sh`.
- On macOS, set the same desktop ID and window title, then run `./install-macos.sh "$HOME/Applications/Code Flow Map + Code.app"`.
- On Windows, pass `-Name 'Code Flow Map + Code' -WindowTitle 'Code Flow — Map + Code'` to `install-windows.ps1` with the usual GTK prefix.

### Go to definition

Ctrl-click a JavaScript or TypeScript symbol in the right-hand diff on Windows or Linux. On macOS, use Cmd-click. Code Flow opens the definition from the checked-out revision in a separate window. The gesture works on added and unchanged lines.

Install the TypeScript compiler once for Code Flow. This setup uses Node and npm and installs into Code Flow's data directory, outside the review clone.

```sh
npm install --prefix "${XDG_DATA_HOME:-$HOME/.local/share}/code-flow/typescript" --ignore-scripts --no-audit --no-fund typescript@5.9.3
```

```powershell
npm install --prefix (Join-Path $env:LOCALAPPDATA 'Code Flow/typescript') --ignore-scripts --no-audit --no-fund typescript@5.9.3
```

If you already maintain a trusted TypeScript installation, set `CODE_FLOW_TYPESCRIPT` to its `lib/typescript.js` before installing the desktop launcher.

### Windows (x64)

Install Git for Windows, the GitHub CLI, Node.js, Rust via rustup, and MSYS2. In the MSYS2 terminal install the native GTK runtime and compiler:

```sh
pacman -S --needed mingw-w64-ucrt-x86_64-gtk3 mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-pkgconf
```

In PowerShell select the Windows GNU toolchain, set up the separate review clone if needed, and build the app. Pass the UCRT64 directory of your MSYS2 installation. With Scoop, the following commands locate it automatically.

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
if (!(Test-Path (Join-Path $HOME 'plancraft-review'))) {
    gh repo clone plancraft/plancraft (Join-Path $HOME 'plancraft-review') -- --filter=blob:none
}
.\install-windows.ps1 -GtkPrefix (Join-Path (scoop prefix msys2) 'ucrt64')
```

Open **Code Flow** from Start. The shortcut uses the installed GTK runtime and the command path and Pi settings from the build shell. The native executable lives in `%LOCALAPPDATA%\Programs\Code Flow`. For headless use from PowerShell, put the UCRT64 `bin` directory on the shell's PATH and invoke the executable with `--pr-flows PR_NUMBER`.

Use **Light mode** in the upper-right corner of either window to switch the appearance. Dark is the default. The review map and source-evidence viewer share the saved preference.

## Review map

- Type part of a branch name, select a recent review, or enter a PR number. **Refresh** fetches branches on the overview. Inside a diff map or flow it reloads the open comparison and shows new changes in the current layout. An unchanged comparison keeps your place. Branches without a PR have an editable comparison base.
- Pan with two-finger scrolling or the middle mouse button. A drag updates the horizontal and vertical scroll offsets together on the GTK frame clock. Card layout and text buffers stay in place during panning.
- Use Ctrl/Cmd + scroll or pinch to zoom around the pointer or gesture center. The zoom controls use the middle of the viewport. **Fit all** shows the board at a reduced scale. Double-click a flow box title, its step, or a file title to zoom and center it. Double-click diff text to select a word. Hold **Ctrl** and double-click a file title or its diff to center the card at a minimum of 100%.
- Left and Right move one populated column at a time and keep your place vertically. Up and Down step through files in the current column. The same arrows select the same files after zooming or panning. Shift + arrow glides by 40% of the viewport while keeping the selected file. Repeated presses adjust the destination during the glide. The app honors the desktop’s reduced-motion setting. **Space**, **V**, or the **Viewed** checkbox marks the file and selects the next unviewed file below it in that column. Selection stays on the file when you unmark it or reach the last unviewed file. Markers survive unrelated commits and expire when the file changes.
- Open **Hide files** to hide any combination of specs and tests, translation files, and files named `index.ts`.
  For example, **Translations** hides `locales/en/common.json` and gettext `.po` files, but leaves application code under `i18n/` visible.
  Hidden files are excluded from map navigation, search, and viewed counts without losing their viewed marks.
  Ctrl/Cmd + F searches displayed diffs.
  Select patch text to attach that exact selection to a chat.
- The **Files** tab jumps to files. **Conversations** reads GitHub comments, reviews and thread replies. Hide and Unhide affect the local view. **Notes** saves formatted text per PR across commits.
- Ctrl/Cmd + B toggles the sidebar. Press **?** for shortcuts. Code Flow remembers sidebar visibility and recently opened reviews.

The review build checks for local changes and in-progress Git operations before switching the dedicated clone. For PRs it fetches the head and base, computes their merge base and reads each patch from those commits. The GTK window reports the current build step and supports cancellation.

### Review a PR by flow

Enter the PR number. **Review by flow** is the first, blue action on the PR overview. Press Enter to open it, or choose **Open diff map** for the folder view. With **Use Pi** selected, Code Flow asks your configured Pi provider, model and thinking level to trace the pinned comparison in the separate review clone. The result uses Flowgen's diagram structure. A short sentence above each box explains the operation’s role in the flow. Inside the box, each statement links to its source line. The app verifies each statement against the Git revision before saving the review. Opening the same comparison reuses it. A new PR head gets a new diagram. To export it, run `code-flow --pi-pr-flows PR_NUMBER`.

Press **Ctrl + Right** for the next flow and **Ctrl + Left** for the previous one. Start at the upper left of each diagram. Follow the main sequence to the right and calls down into their implementations. Click a statement to open its snippet. The arrows show which data, condition or result crosses between operations. A statement can also show unchanged source for context. Use the detail pane’s picker to inspect an attached test, contract or translation.

Pi checks the proposed flows against the changed entry points before tracing them. In a ready diagram, each box groups statements in a function. **Other changes** jumps to file cards on the map for the remaining changed lines, including tests and translations. Select a hunk on a card to open its diff with context. The sidebar counts both lines anchored at diagram steps and all changed lines assigned to the flow. **Changes in this flow** shows the complete Git hunks for that behavior. Select a filename to jump to its patch. For example, when two parts of the UI use different keys in the same translation file, each flow shows the hunk for its own keys. A shared hunk can appear in both. The PR totals count it once.

**You can review the first diagram while the others generate.** Before that, **Browse pinned diff** opens the full Git comparison without interrupting generation. Every published diagram set accounts for every changed path exactly once. When a file already has a flow assignment, its patch appears under that flow’s name with **awaiting diagram** until the trace is ready. Files still awaiting an explanation appear under **Pending flow assignments**. Files with no supported match stay under **Unassigned changes**. Stopping, closing the app, or a later flow timing out does not discard a validated diagram. **Retry remaining diagrams** (or reopen the same pinned comparison with the same selection) resumes from the saved work.

Code Flow uses the [flow-review ADR](ADR-001-flow-review.md) in two separate jobs:

- **Execution path.** Pi names the changed behaviors. For TypeScript and JavaScript, Code Flow parses bounded Git blobs, starting at changed functions, using the base revision for removed code. It resolves direct calls through lexical bindings, relative modules and explicit workspace exports. Pi selects statement IDs and supplies the labels; code supplies the paths, lines, layout and witnessed call/return arrows. Unresolved dynamic calls stay gaps. No dependencies from the reviewed PR are installed or executed. When there is no supported changed statement, Pi uses the existing read-only source-authoring path and its anchor validator instead.
- **File explanations.** A separate job accounts for supporting changes in parallel. Tests that import a changed sibling, single-target re-exports, and matching sets of changed locale keys can inherit their representative file’s flow. Pi explains the other files, including why an assignment is unclear. These relationships don’t generate execution arrows.

The five-minute authoring limit applies to an individual phase, including its correction, not to all diagrams combined. Session logs in the system temporary directory under `code-flow-logs` record when each diagram becomes clickable and the per-message token counters Pi supplied (`input`, `output`, `cacheRead`, `cacheWrite`, `totalTokens`). Missing counters are unknown, not zero.

Use **→** or **Next** to review each entry box and the calls it makes before moving to the next entry box. Calls follow the order of the steps, and a shared box appears once. Next then goes down each column of file cards, from left to right, before opening the next mapped flow. Use **←** or **Back** to retrace that order. **Ctrl + ← / →** switches flows directly. **↓** or **J** moves through the steps and continues to the next review item after the last step. **↑** or **K** retraces that order and lands on the previous box's last step when you cross a box boundary.

When Flowgen identifies the statement behind a connection, its destination appears on that step with an outgoing arrow. Hover the step to trace all its connections, or hover a destination to trace just that route. Click the destination to jump to its box. A case can lead to several calls. Connections authored for a whole box keep their box-level arrows.

Click **Approve box** or the box’s checkbox to approve it and continue to the next review item. **Space** or **V** toggles the approval in place. A box credits the changed lines represented by its steps in its source file. Overlapping lines count once toward the file. Linked tests, translations and other evidence can be opened and reviewed separately.

Read remaining edits in **Other changes** and approve them on their file blocks. The right pane shows all changes in the flow and highlights the selected diagram step or excerpt. A file reaches **Viewed** when all its changes are covered. Progress is saved locally. Earlier approvals carry forward, and boxes get a checkmark when you explicitly approve them.

After a push, **Refresh** keeps box approvals where Code Flow can match the reviewed operation, its source and its outgoing connections. **Review 2 changed boxes**, for example, takes you to the first pending box across all flows. **Since your review** shows the source edits since you last approved that box when both versions are available. Press **Space** or **V** to approve it and the queue count drops. An approved caller can show **Called box changed**. Click it to inspect the callee. New boxes and uncertain matches stay open. For source where Code Flow cannot identify a declaration, it compares the whole file.

Clear **Use Pi** for the deterministic rules view. Tracked Flowgen diagrams with source anchors use the same interactive graph. Legacy exports and plain rules retain their file-based layout. **Back to folders** opens the folder map.

To use an existing PNG's Flowgen definition in an exported PR review, run the following from the Code Flow source checkout. Pass the exact title of the flow to update. Open the result with **Import flow JSON** from the folder diff map.

```sh
node flowgen/attach-diagram.mjs /path/to/review-clone review.json "Connect a workspace" connect.flow.json > connected-review.json
```

To generate the deterministic rules JSON from a terminal or CI, use the configured separate review clone and GitHub CLI credentials:

```sh
code-flow --pr-flows 28118 > review.json
```

From a source checkout on either platform, the equivalent command is `cargo run --quiet --locked -- --pr-flows 28118`. For a default macOS app installation, invoke `"$HOME/Applications/Code Flow.app/Contents/MacOS/code-flow" --pr-flows 28118`.

Each rules run uses the PR head and merge base. Identical revisions, generator version and repository configuration produce the same output. A new push gets a new comparison when you reopen the PR. Git supplies the actual patches. No model or per-PR authoring is required.

Flowgen applies repository rules first, existing tracked Flowgen definitions second, and its bundled Plancraft e-invoicing rules third. Remaining changed JS/TS modules group by relative imports and sibling specs. Isolated files group by repository area. These inferred groups describe relationships visible in source. Step names identify responsibilities; they do not establish runtime order or a PR author's intent.

To teach Flowgen a stable business flow once, commit `.flowgen/review-rules.json` in the reviewed repository. List flows and steps in review order. Path patterns are relative to the Git root. `*` matches within one path segment and `**` can span directories. The first matching step owns the file. Deleted files match their old path, and renamed files can match either path. Every file receives one primary step.

```json
[{"title":"Publish a document","steps":[
  {"purpose":"Receive the publish request","paths":["apps/**/publishEndpoint.*"]},
  {"purpose":"Persist the published document","paths":["packages/**/publishing/**"]}
]}]
```

Flowgen also reads committed `*.flow.json` under `flows/`, `.flowgen/`, and `.cursor/skills/flowgen/output/` at the reviewed head. It matches step files and optional `review.files` and uses the step's review purpose, displayed anchor text, or symbol. Local untracked diagram outputs are excluded so two reviewers see the same comparison.

## Ask Pi and local state

To turn a review note into a code change on your own open PR, select a step, file, or text in the changes pane. Type the request in Chat and press Enter or choose **Prepare edit**. Use **Revise in chat** for a follow-up, or choose **Push to PR** after checking the single-file diff. This editing conversation is separate from diagram generation and from the read-only **Ask** action. Code Flow checks that the PR still points to the reviewed commit before pushing and refreshes the map afterward. It uses your existing Pi settings, Git identity, and GitHub credentials. Test commands are not run by this action.

Each PR has a separate chat. Once Code Flow has checked out the reviewed commit, you can ask about the PR while Flowgen builds its diagram. After the map opens, selecting a file or diff rows attaches that context to your next question. Each message records the reviewed commit. The panel displays the configured model and effort, then the model that answered. Read-only tool access includes `read`, `grep`, `find` and `ls`. Pi reads the local checkout under your account’s filesystem permissions.

Code Flow reuses the existing notes, viewed markers, hidden discussions, recent selections and chat history under `$XDG_STATE_HOME/code-flow`, defaulting to `~/.local/state/code-flow`. A conversation lock protects each Pi session, and the checkout HEAD is checked before and after a response. Stop cancels a request. The deadline is 110 seconds. A per-session log under the system temporary directory’s `code-flow-logs` folder captures errors from desktop launches.

The defaults work with the original installation. For another repository, set `CODE_FLOW_REPO` to its GitHub owner/name, `CODE_FLOW_REVIEW_ROOT` to a separate clone, and `CODE_FLOW_PROTECTED_ROOT` to the main source checkout. Set `PI_CODING_AGENT_DIR` before installing a desktop launcher when using a custom Pi profile.

## Source-evidence flow viewer

```sh
cargo run --locked -- --flow
cargo run --locked -- --flow path/to/flow.json --root "$HOME/plancraft"
cargo run --locked -- --validate-flow path/to/flow.json --root "$HOME/plancraft"
```

The viewer supports both JSON formats, verifies file hashes and line numbers, and lays out sequence, branches, calls, returns and runtime handoffs. Uncertain links have visible warnings. The bundled example describes the source revision against which it was authored. A changed or missing source produces an explanation in the window. **Find function** reads the saved tokensave index for main. **PR diff overview** compares the source checkout with `CODE_FLOW_DIFF_BASE` (default `origin/main`). Middle-drag or WASD pans the diagram. Ctrl + scroll zooms. Full source paths open the indicated line in Zed. See [the flow format](FLOW-FORMAT.md).

## Verification

```sh
cargo test --all-targets --locked
cargo clippy --all-targets --locked -- -D warnings
tests/visual/run.sh
```

The visual suite drives the shipping executable against a real temporary Git clone and offline GitHub and Pi fixtures. Its full-window screenshots come from the previous release at `0d6518bb2a`. It tests intermediate positions during a drag as well as the final image. The same Docker command runs on Linux and macOS. See [visual regression tests](tests/visual/README.md). The [native desktop comparison](tests/visual/native/README.md) also captures the original and Rust windows on the same display and measures painted frame intervals during a sustained drag over 160 files.

## Decisions carried forward from earlier iterations

- Selection follows an explicit click or arrow key. Horizontal navigation considers card height in the neighboring column so wide or off-screen cards remain reachable. The sidebar preference and first-run shortcut help survive restarts. [PR 3](https://github.com/julianhahn/code-flow/pull/3) and [PR 4](https://github.com/julianhahn/code-flow/pull/4)
- Zooming out is part of tracking what remains to review. Ctrl + double-click restores a readable scale, and centering a tall card keeps its header visible. [PR 2](https://github.com/julianhahn/code-flow/pull/2)
- A stale local base can introduce unrelated changes. The rewrite incorporates the open PR’s pinned GitHub base and retarget checks, including a regression with a moving branch. [PR 1](https://github.com/julianhahn/code-flow/pull/1)
- Building a review reads Git snapshots directly. Earlier dependency installation and TypeScript import analysis were removed from the build path. Reference mode retains the existing empty-state behavior. [Dependency removal](https://github.com/julianhahn/code-flow/commit/f667d557bf) and [import analysis change](https://github.com/julianhahn/code-flow/commit/9d7949387f)
- The global theme covers dialogs, popovers and menus as well as the review window. The shared widget helpers check style names against the stylesheet, and tests check text contrast. [Theme and selection decisions](https://github.com/julianhahn/code-flow/pull/4)
- Card controls and borders scale with zoom. The canvas measures actual GTK text layout to keep the next column clear of long wrapped patches. [Card allocation fixes](https://github.com/julianhahn/code-flow/commit/50bf5ae047)
- Reopened Pi sessions reread the user’s configured provider, model and per-model thinking level. [Pi settings change](https://github.com/julianhahn/code-flow/commit/d705b78a35)
