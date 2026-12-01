"""Exercise automatic PR flow generation on the real GTK review map."""
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile

from fixture import PATHS, TITLE, prepare
from navigation import GLib, Atspi, box, children, click, find, midpoint, until as wait_for
from scenarios import exercise, MAIN, RESULTS, pixels, window_id, xdo


def until(description, check, timeout=4):
    def while_allocating():
        try:
            return check()
        except GLib.Error:
            # A graph/patch can be replaced between two AT-SPI tree reads.
            return False
    return wait_for(description, while_allocating, timeout)


def inspector_patch(window, needle):
    def locate():
        close = find(window, "push button", "Close detail")
        if close:
            pane = close.get_parent().get_parent()
            body = find(pane, "text", "")
            if body:
                text = Atspi.Text.get_text(body, 0, -1)
                if needle in text:
                    return text
    return until("inspector did not show " + needle, locate)


def trace_cards(window):
    """Return native GTK cards, including header-only supporting diffs."""
    try:
        board = find(window, "label", "Publish a document").get_parent()
        cards = {}
        for card in children(board):
            if card.get_role_name() != "filler" or card.get_child_count() < 1:
                continue
            header = card.get_child_at_index(0)
            title = header.get_child_at_index(0).get_child_at_index(0)
            path = title.get_description()
            assert path not in cards, f"Repeated diff: {path}"
            body = next((w for w in children(card) if w.get_role_name() == "text"), None)
            cards[path] = (box(card), body.get_text(0, -1) if body else "", card)
        return cards
    except (AttributeError, GLib.Error):
        # GTK replaces the accessible tree while filtering or changing zoom.
        return {}


def check_trace_positions(window, visible_paths):
    def collect():
        cards = trace_cards(window)
        if cards.keys() == visible_paths and all(b[0] > -100000 for b, _, _ in cards.values()):
            return cards

    cards = until("Diff cards missing after layout", collect)
    bounds = {key: cards[path][0] for key, path in PATHS.items() if path in cards}
    caller, helper, nested, outcome = (bounds[key] for key in ("web", "model", "shared", "worker"))
    assert "return prepareModel(document);" in cards[PATHS["web"]][1]
    assert abs(caller[1] - outcome[1]) <= 2, (caller, outcome)
    assert outcome[0] > max(caller[2], helper[2]), (caller, helper, outcome)
    assert caller[3] < helper[1] and helper[0] < caller[2], (caller, helper)
    assert helper[3] < nested[1] and nested[0] < helper[2], (helper, nested)
    return caller[2] - caller[0]


def check_compact_diffs(window):
    tail = "latestSupportedRevision"
    primary = PATHS["worker"]
    supporting = PATHS["spec"]

    def file_card(path, predicate):
        def probe():
            item = trace_cards(window).get(path)
            if item and predicate(item[1]):
                return item
        return until(f"Unexpected patch content for {path}", probe)

    def toggle(path, label):
        card = file_card(path, lambda _: True)[2]
        click(*midpoint(find(card, "push button", label)))

    bounds, preview, _ = file_card(primary, lambda body: "export function publish" in body)
    assert tail not in preview and len(preview.splitlines()) <= 8, preview
    file_card(supporting, lambda body: not body)
    toggle(primary, "Expand diff")
    expanded, _, _ = file_card(primary, lambda body: tail in body)
    assert expanded[3] - expanded[1] > bounds[3] - bounds[1]
    toggle(primary, "Collapse diff")
    file_card(primary, lambda body: body and tail not in body)

    toggle(supporting, "Expand diff")
    file_card(supporting, lambda body: "publishes a document" in body)
    toggle(supporting, "Collapse diff")
    file_card(supporting, lambda body: not body)

    xdo("key", "ctrl+f")
    xdo("type", tail)
    until("search omitted a collapsed patch line", lambda: find(window, "label", "1 / 1"))
    _, full, card = file_card(primary, lambda body: tail in body)
    body = next(w for w in children(card) if w.get_role_name() == "text")
    def hit_visible():
        glyph = body.get_character_extents(full.index(tail), Atspi.CoordType.SCREEN)
        left, top, right, bottom = box(card.get_parent())
        return left <= glyph.x < right and top <= glyph.y < bottom
    until("search found the hidden line but did not scroll it into view", hit_visible)
    xdo("key", "Escape")
    file_card(primary, lambda body: body and tail not in body)


def check_scrollbar_drag(window):
    board = find(window, "label", "Publish a document").get_parent()
    bars = [bar for bar in children(board.get_parent()) if bar.get_role_name() == "scroll bar"]
    assert len(bars) == 2
    marker = trace_cards(window)[PATHS["web"]][2]
    for bar in bars:
        left, top, right, bottom = box(bar)
        horizontal = right - left > bottom - top
        axis = 0 if horizontal else 1
        # Exercise a persistent native thumb even on desktops that prefer overlay scrollbars.
        assert (top >= box(board)[3] if horizontal else left >= box(board)[2])
        start = (left + 12, (top + bottom) // 2) if horizontal else ((left + right) // 2, top + 12)
        before = box(marker)[axis]
        initial = bar.get_current_value()
        assert initial == 0 and bar.get_maximum_value() > 0
        xdo("mousemove", *start, "mousedown", 1, "sleep", 0.12)
        try:
            assert bar.get_current_value() == initial, "Pressed the trough instead of the thumb"
            for distance in (13, 24):
                x, y = start
                previous = bar.get_current_value()
                xdo("mousemove", x + (distance if horizontal else 0),
                    y + (0 if horizontal else distance))
                until("the held thumb did not follow the mouse", lambda: bar.get_current_value() > previous)
                until("thumb moved without scrolling the diff",
                      lambda: abs((before - box(marker)[axis]) - bar.get_current_value()) <= 2)
            xdo("mousemove", *start)
            until("thumb failed to drag back", lambda: bar.get_current_value() <= 1)
        finally:
            xdo("mouseup", 1)


def check_drag_highlight(window, title):
    board = find(window, "label", title).get_parent()
    left, top, right, bottom = box(board)
    for card in children(board):
        if card.get_role_name() != "filler" or card.get_child_count() < 2:
            continue
        body = next((w for w in children(card) if w.get_role_name() == "text"), None)
        if not body:
            continue
        content = body.get_text(0, -1)
        for word in re.finditer(r"[A-Za-z]{5,}", content):
            a = body.get_character_extents(word.start(), Atspi.CoordType.SCREEN)
            b = body.get_character_extents(word.end()-1, Atspi.CoordType.SCREEN)
            x, y, end = a.x+1, a.y+a.height//2, b.x+b.width-1
            if left < x < end < right and top < y < bottom:
                xdo("mousemove", x, y, "mousedown", 1, "mousemove", end, y, "mouseup", 1)
                until("drag did not select diff text", lambda: body.get_n_selections())
                def highlighted():
                    region = pixels(MAIN).crop((x, a.y, end, a.y+a.height))
                    return sum(n for n, rgb in region.getcolors(region.width*region.height)
                               if rgb == (88, 166, 255)) >= region.width
                until("selected characters have no visible dark-mode highlight", highlighted)
                return
    raise AssertionError("No visible diff text to drag across")


def check_refresh_approvals(command):
    with tempfile.TemporaryDirectory() as temp:
        home = Path(temp)
        env = prepare(home, trace=True)
        (home / "state/code-flow/help-seen").touch()
        (home / "state/code-flow/sidebar-hidden").touch()
        nodes = ["Prepare review", "Prepare model", "Format name", "Confirm publication",
                 "Publish request", "Publish document"]

        def review(_):
            Atspi.init()
            window = until("review window", lambda: find(Atspi.get_desktop(0), "frame", MAIN))
            xdo("windowfocus", window_id())

            def control(role, name):
                return until(name, lambda: find(window, role, name), timeout=18)

            def press(name):
                assert control("push button", name).do_action(0)

            def checked(name):
                return control("check box", "Approve box: " + name).get_state_set().contains(Atspi.StateType.CHECKED)

            press("Pr · " + TITLE)
            flow = control("push button", "Review by flow")
            folder = control("push button", "Open diff map")
            assert box(flow)[2] < box(folder)[0], "Review by flow should be the first action"
            until("flow action missing its primary blue fill", lambda:
                  any(color == (31, 111, 235) and count > 100 for count, color in
                      pixels(MAIN).crop(box(flow)).getcolors(100000)))
            destination = RESULTS / "pr_flows"
            destination.mkdir(exist_ok=True, parents=True)
            pixels(MAIN).save(destination / "overview-actions.png")
            xdo("key", "Return")
            control("label", "0 / 6 boxes approved")
            for name in nodes:
                assert control("check box", "Approve box: " + name).do_action(0)
            control("label", "6 / 6 boxes approved")
            # Model a reviewer upgrading between pushes. The old install saved
            # the six exact box approvals and the cached flow, without a catalog.
            with sqlite3.connect(home / "state/code-flow/review-progress.sqlite3") as db:
                db.execute("DELETE FROM snapshot_boxes")
                db.execute("DELETE FROM box_snapshots")

            source = home / "source"
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=source, env=env, text=True).strip()

            pr = json.loads((home / "pr.json").read_text())
            git("switch", pr["headRefName"])
            for file, anchor, guard in [
                ("web", "  return prepareModel(document);", '  if (!document) throw Error("Missing document");'),
                ("shared", "  return name.trim();", '  if (!name) return "";'),
            ]:
                path = source / PATHS[file]
                code = path.read_text()
                assert anchor in code
                path.write_text(code.replace(anchor, guard + "\n" + anchor))
            git("commit", "-am", "Guard two operations before their original calls")
            git("update-ref", "refs/pull/42/head", "HEAD")
            pr["headRefOid"] = git("rev-parse", "HEAD")
            (home / "pr.json").write_text(json.dumps(pr))
            (home / "flowgen-called").unlink()
            press("Refresh")
            control("label", "4 / 6 boxes approved")
            assert [name for name in nodes if not checked(name)] == ["Prepare review", "Format name"]
            press("Called box changed")
            inspector_patch(window, 'if (!name) return ""')
            assert checked("Prepare model")
            press("Review 2 changed boxes")
            delta = control("toggle button", "Since your review")
            assert delta.get_state_set().contains(Atspi.StateType.CHECKED)
            inspector_patch(window, "Missing document")
            pixels(MAIN).save(destination / "changed-boxes.png")
            xdo("key", "v")
            press("Review 1 changed box")
            inspector_patch(window, 'if (!name) return ""')
            xdo("key", "v")
            control("label", "6 / 6 boxes approved")
            until("last changed box still pending", lambda: not find(window, "push button", "Review 1 changed box"))
            until("caller hint still present", lambda: not find(window, "push button", "Called box changed"))

        exercise(command, env, review, None, failure_directory=home)


def check_chat_during_authoring(command, env, home):
    gate = home / "hold-authoring"
    author_started = home / "flowgen-called"
    metadata = home / "pr.json"
    question = "What changed in this PR?"
    answer = "This PR adds document publishing."

    def review(_):
        Atspi.init()
        window = until("review window", lambda: find(Atspi.get_desktop(0), "frame", MAIN))
        xdo("windowfocus", window_id())

        def control(role, name):
            return until(name, lambda: find(window, role, name), timeout=15)

        click(*midpoint(control("push button", "Pr · " + TITLE)))
        pr = json.loads(metadata.read_text())
        for turn, trigger in enumerate(("Review by flow", "Refresh"), start=1):
            if trigger == "Refresh":
                # Leave an old file selected as a new head arrives.
                assert control("push button", "Prepare the review model").do_action(0)
                control("label", f"PR #42 · {pr['headRefOid'][:10]} · {PATHS['web']}")
                def git(*args):
                    return subprocess.check_output(["git", *args], cwd=home / "source", env=env, text=True).strip()
                git("switch", pr["headRefName"])
                git("commit", "--allow-empty", "-m", "Advance the PR head")
                git("update-ref", "refs/pull/42/head", "HEAD")
                pr["headRefOid"] = git("rev-parse", "HEAD")
                metadata.write_text(json.dumps(pr))
                author_started.unlink()
            gate.touch()
            click(*midpoint(control("push button", trigger)))
            until("Flowgen never started", author_started.exists, timeout=15)
            send = control("push button", "Send")
            panel = send.get_parent().get_parent()
            entry = next(child for child in children(panel) if child.get_role_name() == "text")
            until("Chat input disabled while Flowgen is reading the PR",
                  lambda: entry.get_state_set().contains(Atspi.StateType.SENSITIVE))
            click(*midpoint(entry))
            xdo("type", question)
            xdo("key", "Return")
            control("label", f"You · {pr['headRefOid'][:10]} · overview")
            control("label", "Ready")
            control("label", answer)
            transcript, = (home / "state/code-flow/chats").glob("*/conversation.jsonl")
            history = [json.loads(row) for row in transcript.read_text().splitlines()]
            assert [(row["role"], row["text"]) for row in history] == [("user", question), ("assistant", answer)] * turn
            context = history[-2]["context"]
            assert context["pr"] == 42 and context["head"] == pr["headRefOid"]
            assert context["file"] is None and context["diff"] is None and not context["selection"]
            chat_session = Path((home / "chat-session").read_text())
            assert chat_session.parent == transcript.parent
            assert Path(author_started.read_text()).parent != chat_session.parent
            gate.unlink()
            control("label", f"Diagrams ready · {len(PATHS)} changed files · {pr['headRefOid'][:10]}")
            control("push button", "Select box: Prepare review")

    try:
        exercise(command, env, review, None, failure_directory=home)
    finally:
        gate.unlink(missing_ok=True)


def check_behavior_graph(command):
    check_refresh_approvals(command)
    with tempfile.TemporaryDirectory() as temp:
        home = Path(temp)
        env = prepare(home, trace=True)
        (home / "state/code-flow/help-seen").touch()
        check_chat_during_authoring(command, env, home)
        (home / "state/code-flow/sidebar-hidden").touch()
        bundle = subprocess.check_output([*command, "--pi-pr-flows", "42"], env=env)
        flow = json.loads(bundle)["flows"][0]
        graph = flow["graph"]
        file_count = len({path for step in flow["steps"] for path in step["files"]})
        destination = RESULTS / "pr_flows"
        destination.mkdir(exist_ok=True, parents=True)
        assert {e["kind"] for e in graph["edges"]} >= {"handoff", "response", "call", "return"}
        assert len([n for n in graph["nodes"] if n["file"] == PATHS["web"]]) == 2
        assert sum(s["files"].count(PATHS["web"]) for s in flow["steps"]) == 1

        def review(reopened):
            Atspi.init()
            window = until("review window", lambda: find(Atspi.get_desktop(0), "frame", MAIN))
            xdo("windowfocus", window_id())

            def control(role, name):
                return until(name, lambda: find(window, role, name), timeout=15)

            def activate(name):
                # Native GTK activation also works for a node several screens away.
                assert control("push button", name).do_action(0), name

            def checkbox_state(label, checked):
                check = control("check box", label)
                until(f"{label} should be {'checked' if checked else 'unchecked'}",
                      lambda: check.get_state_set().contains(Atspi.StateType.CHECKED) == checked)
                return check

            def box_count(done):
                control("label", f"{done} / {len(graph['nodes'])} boxes approved")

            activate("Pr · " + TITLE)
            activate("Review by flow")
            box_count(int(reopened))
            if not reopened:
                # This review has one diagram followed by a file-based group.
                changes = control("text", "Changes in this flow")
                assert '+export const confirmationLabel = "Publish";' in Atspi.Text.get_text(changes, 0, -1)
                xdo("key", "ctrl+Right")
                control("label", "Unassigned changes")
                until("deleted guide missing from the fallback flow",
                      lambda: "-Old publishing guide." in Atspi.Text.get_text(changes, 0, -1))
                xdo("key", "ctrl+Right", "ctrl+Left")
                control("push button", "Select box: Prepare review")
                xdo("key", "ctrl+Left")
                # Navigation starts on the upper-left box with its detail closed.
                xdo("key", "v")
                checkbox_state("Approve box: Prepare review", True)
                box_count(1)
                xdo("key", "j")
                control("label", "Receive the document for review")
                xdo("key", "j")
                control("label", "Prepare the review model")
                activate("Follow Prepare the review model to Prepare model")
                inspector_patch(window, "return format(document.name);")
                xdo("key", "Up")
                control("label", "Receive the document for review")
                xdo("key", "j")
                xdo("key", "k")
                control("label", "Receive the document for review")
                xdo("key", "Down")
                inspector_patch(window, "return format(document.name);")
                xdo("key", "Down")
                inspector_patch(window, "return name.trim();")
                xdo("key", "Up", "Up", "Right")
                inspector_patch(window, "return publishRpc(document);")
                box_count(1)
                return

            activate("Prepare the review model")
            first = inspector_patch(window, "return prepareModel(document);")
            assert "publishRpc(document)" not in first and "confirmationLabel" not in first
            assert not find(window, "check box", "File viewed")
            checkbox_state("Approve box: Prepare review", True)
            checkbox_state("Approve box: Confirm publication", False)
            activate("Format the document name")
            picker = control("combo box", "Source · model.ts")
            click(*midpoint(picker))
            xdo("key", "End", "Return")
            inspector_patch(window, "return prepareModel(document);")
            xdo("key","v")
            box_count(1)
            activate("Request publication")
            inspector_patch(window, "return publishRpc(document);")
            xdo("key", "v")
            checkbox_state("Approve box: Confirm publication", True)
            box_count(2)
            control("label", f"0 / {file_count} files viewed")
            pixels(MAIN).save(destination / "approved-box.png")
            full = control("toggle button", "Full file diff")
            assert full.do_action(0)
            inspector_patch(window, "confirmationLabel")
            assert not find(window, "check box", "File viewed")
            xdo("key", "v")
            box_count(2)
            assert full.do_action(0)
            activate("Review file changes")
            extra = inspector_patch(window, 'confirmationLabel = "Publish"')
            assert "return prepareModel(document);" not in extra
            control("label", "4/6 changes approved")
            xdo("key", "v")
            box_count(2)
            activate("Approve shown changes")
            control("label", "6/6 changes approved · File viewed")
            control("label", f"1 / {file_count} files viewed")
            activate("Back to folders")
            control("label", f"✓ 1 / {len(PATHS)} viewed")
            title = control("label", "M  Review.tsx")
            header = title.get_parent().get_parent()
            assert find(header, "check box", "Viewed").get_state_set().contains(Atspi.StateType.CHECKED)
            activate("Review by flow")
            activate("Prepare the review model")
            inspector_patch(window, "return prepareModel(document);")
            checkbox_state("Approve box: Prepare review", True)
            xdo("key", "v")
            box_count(1)
            control("label", f"0 / {file_count} files viewed")
            activate("Close detail")

            def check_summaries():
                for node in graph["nodes"]:
                    summary = control("label", node["summary"])
                    heading = control("push button", "Select box: " + node["title"])
                    frame = summary.get_parent()
                    ancestor = heading.get_parent()
                    while ancestor and ancestor != frame:
                        ancestor = ancestor.get_parent()
                    assert ancestor == frame
                    left, top, right, bottom = box(summary)
                    assert top < bottom <= box(heading)[1], node["title"]
                    # The final glyph of a wrapped sentence stays in its card.
                    glyph = summary.get_character_extents(summary.get_character_count() - 1,
                                                          Atspi.CoordType.SCREEN)
                    assert left <= glyph.x < right and top <= glyph.y < bottom, node["title"]

            check_summaries()
            def check_outlet_alignment():
                activate("Select box: Prepare review")
                activate("Close detail")
                xdo("mousemove", 1, 1)
                port = control("push button", "Follow Prepare the review model to Prepare model")
                heading = control("push button", "Select box: Prepare review")
                source = next(n for n in graph["nodes"] if n["title"] == "Prepare review")
                summary = control("label", source["summary"])
                # This exit uses the second anchor's purple ink in either theme.
                # Inspect the painted rail, since pre-allocation row estimates drift at zoom.
                def rail_meets_port():
                    x = box(summary.get_parent())[2] + 5
                    _, y = midpoint(port)
                    patch = pixels(MAIN).crop((x, y - 2, x + 4, y + 3))
                    return any(b > r + 24 and r > g + 18 for r, g, b in patch.getdata())
                try:
                    until("connector is detached from its source button", rail_meets_port)
                except AssertionError:
                    print("source frame / outlet / header", box(summary.get_parent()), box(port), box(heading))
                    pixels(MAIN).save(destination / "branch-alignment-failure.png")
                    raise
            check_outlet_alignment()
            for payload in ("↓ document", "→ publish RPC", "← published record"):
                edge = control("push button", payload)
                until("edge caption ellipsized to a few pixels: " + payload,
                      lambda: box(edge)[2] - box(edge)[0] >= 5 * len(payload))
            activate("−")
            check_summaries()
            check_outlet_alignment()
            activate("85%")
            activate("Send the publish request")
            inspector_patch(window, 'backend.request("publish", document)')
            approve_context = find(window, "check box", "Approve snippet")
            assert not approve_context or not approve_context.get_state_set().contains(Atspi.StateType.SENSITIVE)
            activate("Return the published document")
            snippet = inspector_patch(window, "published: true")
            assert "latestSupportedRevision" not in snippet
            full = control("toggle button", "Full file diff")
            assert full.do_action(0)
            inspector_patch(window, "latestSupportedRevision")
            picker = control("combo box", "Source · publish.ts")
            click(*midpoint(picker))
            xdo("key", "End", "Return")
            inspector_patch(window, 'it("publishes a document")')
            activate("Close detail")
            control("push button", "Select box: Prepare review")
            assert not find(window, "check box", "Approve snippet")
            pixels(MAIN).save(destination / "authored-graph.png")

        for reopened in (False, True):
            exercise(command, env, review, reopened, failure_directory=home)


def run(command):
    check_behavior_graph(command)
    with tempfile.TemporaryDirectory() as temp:
        home = Path(temp)
        env = prepare(home, trace=True)
        env["GTK_OVERLAY_SCROLLING"] = "1"
        (home / "state/code-flow/help-seen").touch()
        export = subprocess.check_output([*command, "--pr-flows", "42"], env=env)
        assert export == subprocess.check_output([*command, "--pr-flows", "42"], env=env)
        authored_cmd = [*command, "--pi-pr-flows", "42"]
        authored = subprocess.check_output(authored_cmd, env=env)
        authored_bundle = json.loads(authored)
        assert authored_bundle["author"]["model"] == "fixture-author"
        authored_paths = [
            p for flow in authored_bundle["flows"] for step in flow["steps"] for p in step["files"]
        ]
        assert sorted(authored_paths) == sorted(PATHS.values())
        assert authored == subprocess.check_output(authored_cmd, env=env)
        flows = json.loads(export)["flows"]
        assert sorted(p for f in flows for s in f["steps"] for p in s["files"]) == sorted(PATHS.values())

        # Existing file-based exports are still readable, but a fresh author
        # must return a real diagram. Model a previously saved legacy bundle.
        def step(purpose, sequence, depth, keys, **fields):
            return dict(purpose=purpose, sequence=sequence, depth=depth,
                        files=[PATHS[key] for key in keys], **fields)
        authored_bundle["flows"] = [
            dict(title="Publish a document", steps=[
                step("prepareReview()", 0, 0, ["web"]),
                step("prepareModel()", 0, 1, ["model"], parent=0, call_label="prepare document", return_label="prepared model"),
                step("format()", 0, 2, ["shared"], parent=1, call_label="document name", return_label="formatted name"),
                step("publish()", 1, 0, ["worker", "spec"], references=[PATHS["shared"]]),
            ]),
            dict(title="Unassigned changes", steps=[step("Review remaining files", 0, 0, ["types","other"])]),
        ]
        cache, = (home / "state/code-flow").glob(f"authored-flows-*/{authored_bundle['merge']}-{authored_bundle['head']}.json")
        cache.write_text(json.dumps(authored_bundle))

        # Hold the actual local fetch open long enough to interact with the toolbar.
        uploader = home / "delayed-upload"
        uploader.write_text('#!/bin/sh\nsleep 2\nexec git-upload-pack "$@"\n')
        uploader.chmod(0o755)


        def review(_):
            Atspi.init()
            xdo("windowfocus", window_id())
            desktop = Atspi.get_desktop(0)
            window = until("review window", lambda: find(desktop, "frame", MAIN))

            def press(label):
                button = until(label, lambda: find(window, "push button", label), timeout=15)
                click(*midpoint(button))

            press("Pr · " + TITLE)
            press("Review by flow")
            def label_visible(label):
                try:
                    return find(window, "label", label)
                except GLib.Error:
                    return False
            until("authored flow", lambda: label_visible("Publish a document"))
            until("unassigned files", lambda: find(window, "label", "Unassigned changes"))
            check_scrollbar_drag(window)
            press("Sidebar")
            press("Fit all")
            legend = ("Call", "Return", "Selected file")
            def legend_bounds():
                return [box(until(name, lambda: label_visible(name))) for name in legend]
            fixed_bounds = legend_bounds()
            all_paths = set(PATHS.values())
            width = check_trace_positions(window, all_paths)
            compact_relations = ("↓ From 1 · prepare document", "↑ To 1 · prepared model",
                                 "↓ From 2 · document name", "↑ To 2 · formatted name")
            full_relations = ("↓ prepare document", "↑ prepared model",
                              "↓ document name", "↑ formatted name")
            for relation in compact_relations:
                until(relation, lambda: label_visible(relation))
            connections = find(window, "check box", "Show all connections")
            assert not connections.get_state_set().contains(Atspi.StateType.CHECKED)
            helper = trace_cards(window)[PATHS["model"]][2]
            click(*midpoint(helper.get_child_at_index(0).get_child_at_index(0)))
            selected = "Publish a document › prepareModel() · model.ts"
            until("helper patch selected", lambda: label_visible(selected))
            for relations in (full_relations, compact_relations):
                click(*midpoint(connections))
                for relation in relations:
                    until(relation, lambda: label_visible(relation))
                assert label_visible(selected), "Changing connections lost the selected patch"
            press("+")
            until("Zoom did not resize caller card",
                  lambda: check_trace_positions(window, all_paths) > width)
            press("+")
            xdo("key", "shift+Up", "shift+Left")
            title = until("flow heading", lambda: label_visible("Publish a document"))
            until("flow title outside viewport", lambda: box(title)[1] >= box(title.get_parent())[1])
            assert legend_bounds() == fixed_bounds, "Zoom or pan moved the flow legend"
            for call, result, heading in [
                (*compact_relations[:2], "2. prepareModel()"),
                (*compact_relations[2:], "3. format()"),
            ]:
                caption = until(call, lambda: label_visible(call))
                returned = until(result, lambda: label_visible(result))
                target = until(heading, lambda: label_visible(heading))
                for label, following in [(caption, returned), (returned, target)]:
                    # A wrapped GTK label can paint outside its measured allocation.
                    last = label.get_character_extents(label.get_character_count() - 1,
                                                       Atspi.CoordType.SCREEN)
                    assert last.y + last.height <= box(following)[1] + 1, label.get_name()
            destination = RESULTS / "pr_flows"
            destination.mkdir(exist_ok=True, parents=True)
            pixels(MAIN).save(destination / "authored-review.png")
            toggle = find(window, "toggle button", "Hide specs")
            click(*midpoint(toggle))
            check_trace_positions(window, all_paths - {PATHS["spec"]})
            click(*midpoint(find(window, "toggle button", "Specs hidden (1)")))
            check_compact_diffs(window)
            press("Back to folders")
            until("folder layout restored", lambda: label_visible("DBTYPES"))
            assert not any(label_visible(name) for name in legend), "Flow legend visible in folder view"
            assert not find(window, "check box", "Show all connections"), "Folder map has flow controls"
            press("Review by flow")
            until("flow layout restored", lambda: label_visible("Publish a document"))
            legend_bounds()
            press("Sidebar")
            press("Back to overview")
            click(*midpoint(find(window, "check box", "Use Pi")))
            press("Review by flow")
            until("generated flow title", lambda: find(window, "label", flows[0]["title"]))
            until("first step", lambda: find(window, "label", "1. " + flows[0]["steps"][0]["purpose"]))
            subprocess.run(["git", "-C", str(home / "plancraft-review"), "config",
                            "remote.origin.uploadpack", str(uploader)], check=True)
            # Push a new head after the flow is already on screen.
            source = home / "source"
            def git(*args):
                return subprocess.check_output(["git", "-C", str(source), *args], env=env, text=True).strip()
            git("switch", "feature/publishing")
            (source / "extra").mkdir()
            (source / "extra" / "change.txt").write_text("New PR change")
            git("add", "extra")
            git("commit", "-m", "Extend open PR")
            git("update-ref", "refs/pull/42/head", "HEAD")
            metadata = json.loads((home / "pr.json").read_text())
            metadata["headRefOid"] = git("rev-parse", "HEAD")
            (home / "pr.json").write_text(json.dumps(metadata))
            press("Refresh")
            until("fetch has no progress feedback", lambda: find(window, "push button", "Refreshing…"))
            for label in ["Sidebar", "?", "Home"]:
                control = find(window, "push button", label)
                assert control.get_state_set().contains(Atspi.StateType.SENSITIVE), label
            press("Sidebar")
            def refreshed():
                try:
                    return find(window, "label", "extra · other changes")
                except GLib.Error:
                    # Old cards disappear from the accessibility tree during replacement.
                    return False
            until("new PR change missing from refreshed flow", refreshed, timeout=20)
            light = find(window, "check box", "Light mode")
            click(*midpoint(light))
            until("light canvas did not repaint", lambda: sum(n for n, rgb in pixels(MAIN).getcolors(2000000) if rgb == (244,246,248)) > 500)
            click(*midpoint(light))
            check_drag_highlight(window, flows[0]["title"])
            press("Back to folders")
            until("folder layout restored", lambda: find(window, "label", "DBTYPES"))
            press("Review by flow")
            until("flow layout restored", lambda: find(window, "label", flows[0]["title"]))

        exercise(command, env, review, None, failure_directory=home)


if __name__ == "__main__":
    run([sys.argv[1]])
