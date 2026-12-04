//! Opt-in native desktop benchmark. Drives the real Review by flow button;
//! never inserts a bundle or calls the generator in place of the UI.
use super::*;
use std::time::Instant;

fn until(what: &str, seconds: u64, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    let main = glib::MainContext::default();
    while !ready() {
        main.iteration(false);
        assert!(start.elapsed().as_secs() < seconds, "Timed out: {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn mapped_widget<T: glib::object::IsA<gtk::Widget>>(
    widget: &gtk::Widget,
    accepts: &impl Fn(&T) -> bool,
) -> Option<T> {
    if !widget.is_mapped() {
        return None;
    }
    if let Ok(item) = widget.clone().downcast::<T>() {
        if accepts(&item) {
            return Some(item);
        }
    }
    widget
        .downcast_ref::<gtk::Container>()?
        .children()
        .iter()
        .find_map(|w| mapped_widget(w, accepts))
}

fn highlighted(view: &gtk::TextView, name: &str) -> bool {
    let buffer = view.buffer().unwrap();
    let tag = buffer.tag_table().unwrap().lookup(name).unwrap();
    let mut line = buffer.iter_at_mark(&buffer.get_insert().unwrap());
    line.set_line_offset(0);
    line.has_tag(&tag)
}

fn double_click(widget: &impl IsA<gtk::Widget>) {
    use glib::translate::{ToGlibPtr, ToGlibPtrMut};

    let mut event = gdk::Event::new(gdk::EventType::DoubleButtonPress);
    unsafe {
        let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
        (*raw).button.button = 1;
        (*raw).button.window = widget.window().unwrap().to_glib_full();
    }
    assert!(widget.emit_by_name::<bool>("button-press-event", &[&event]));
}

#[test]
#[ignore = "requires a visible GTK desktop and a capture directory"]
fn map_and_code_keeps_the_action_with_its_diff() {
    let output = PathBuf::from(std::env::var_os("CODE_FLOW_BENCH_OUTPUT").unwrap());
    assert!(std::env::var_os("XDG_STATE_HOME").is_some());
    fs::create_dir_all(&output).unwrap();
    let state = backend::state_dir();
    fs::create_dir_all(&state).unwrap();
    let theme = if std::env::var_os("CODE_FLOW_TEST_DARK").is_some() {
        "dark"
    } else {
        "light"
    };
    fs::write(state.join("appearance"), theme).unwrap();
    gtk::init().unwrap();
    let app = App::new(crate::theme::Appearance::new(true));
    let files = [
        "Editor/BalanceBlock/index.tsx",
        "document/italianInvoiceDiscount.ts",
        "pdf/generatePdfBlocks.ts",
        "pdf/finishPreview.ts",
        "translations/a.json",
        "translations/b.json",
        "translations/c.json",
    ];
    let patch = "@@ -270,3 +270,5 @@ BalanceBlock\n   return (\n-    <BalanceRow key={key} />\n+    <Fragment key={key}>\n+      <BalanceRow />\n+      {showHint && <DiscountHint />}\n+    </Fragment>\n   )\n";
    let helper = "@@ -10,2 +10,3 @@\n export function supportsDiscount(document) {\n+  return document.taxType.startsWith('IT-')\n }\n";
    let head = "b".repeat(40);
    let base = "a".repeat(40);
    let review = backend::Review {
        head: head.clone(),
        base: base.clone(),
        merge: base.clone(),
        scope: backend::pr_scope(27698),
        files: files
            .iter()
            .enumerate()
            .map(|(i, path)| crate::canvas::FilePatch {
                path: (*path).into(),
                old_path: (*path).into(),
                status: "M".into(),
                patch: if i == 0 { patch.into() } else { helper.into() },
                file_commit: None,
            })
            .collect(),
    };
    let first = "Keep one discount row and make room for the hint.";
    let next = "Check whether the document qualifies for the hint.";
    let bundle = json!({"format":"flowgen-pr-review-v1","head":head,"merge":base,
    "file_roles":[{"path":files[4],"why":"Localize the preview notice."}],
    "flows":[{"title":"Read the discount hint in the price block","description":"The editor still shows one discount. The hint explains what changes in the PDF.",
        "steps":[{"purpose":"Review the discount hint","files":&files[..3],"node":"hint"},
            {"purpose":"Review the translations","files":&files[4..]}],
        "graph":{"nodes":[
            {"id":"hint","title":"Show the discount hint","file":files[0],"layer":"Editor","depth":0,"sequence":0,
             "summary":"The editor still shows one discount. The hint explains what changes in the PDF.",
             "anchors":[{"line":271,"kind":"return","show":first},{"line":273,"kind":"call","show":next}]},
            {"id":"check","title":"Check discount eligibility","file":files[1],"layer":"Shared check","depth":1,"sequence":0,
             "anchors":[{"line":11,"kind":"return","show":"Check which VAT type the document uses."}]},
            {"id":"pdf","title":"Prepare the PDF positions","file":files[2],"layer":"PDF preview","depth":0,"sequence":1,
             "anchors":[{"line":11,"kind":"return","show":"Prepare the discount positions for the PDF."}]}
        ],"edges":[{"from":"hint","to":"check","kind":"call","label":"Check eligibility","fromAnchor":1}]}
    },{
        "title":"Finish the PDF preview",
        "steps":[{"purpose":"Finish the preview","files":[files[3]],"node":"finish"}],
        "graph":{"nodes":[{
            "id":"finish","title":"Finish the preview","file":files[3],"layer":"PDF preview","depth":0,"sequence":0,
            "anchors":[{"line":11,"kind":"return","show":"Show the completed preview."}]
        },{
            "id":"check-preview","title":"Check the preview","file":files[3],"layer":"PDF preview","depth":0,"sequence":1,
            "anchors":[{"line":10,"kind":"call","show":"Check which document is open."}]
        }],"edges":[]}
    }]});
    app.selection.replace(Some((String::new(),Some(json!({"number":27698,"title":"Explain the discount in PDF preview","headRefOid":head,"baseRefOid":base,"state":"OPEN","changedFiles":3})))));
    app.show_overview();
    app.window.show_all();
    app.mode.set_active(Some(1));
    app.pr.set_text("27698");
    app.notebook.hide();
    app.cancel.replace(Some(Arc::new(AtomicBool::new(false))));
    app.draw_map(
        &review,
        Some(&serde_json::to_vec(&bundle).unwrap()),
        false,
        None,
    );
    let wait_frame = || {
        let frame = Instant::now();
        until("paint the redesign", 8, || {
            frame.elapsed() >= Duration::from_millis(450)
        });
    };
    until("open Review maximized", 5, || app.window.is_maximized());
    let state = app.window.window().unwrap().state();
    assert!(!state.contains(gdk::WindowState::FULLSCREEN));
    assert!(app.window.is_decorated());
    until("show the flow map", 10, || app.map_visible());
    wait_frame();
    let board = app.board.borrow().clone().unwrap();
    let columns = mapped_widget(board.widget.upcast_ref(), &|pane: &gtk::Paned| {
        pane.widget_name() == "code-flow-review-columns"
    })
    .unwrap();
    until("allocate the map and code near half the window", 5, || {
        let map_share = f64::from(columns.position()) / f64::from(columns.allocated_width());
        (0.44..=0.54).contains(&map_share) && columns.child2().unwrap().allocated_width() > 0
    });
    assert!(
        mapped_widget(board.widget.upcast_ref(), &|label: &gtk::Label| {
            label.text() == "90%"
        })
        .is_some()
    );

    if std::env::var_os("CODE_FLOW_TEST_DPI_ONLY").is_some() {
        assert_eq!(app.window.scale_factor(), 2);
        crate::widgets::capture_window(&app.window, &output.join("review-high-dpi.png"));
        return;
    }
    let assert_progress = |title: &str, reviewed: &str, fraction: f64| {
        let progress = mapped_widget(board.widget.upcast_ref(), &|widget: &gtk::Box| {
            widget.style_context().has_class("review-progress")
        })
        .unwrap();
        for (class, expected) in [
            ("review-progress-remaining", title),
            ("review-progress-reviewed", reviewed),
        ] {
            let label = mapped_widget(progress.upcast_ref(), &|label: &gtk::Label| {
                label.style_context().has_class(class)
            })
            .unwrap();
            assert_eq!(label.text().as_str(), expected);
        }
        let meter = mapped_widget(progress.upcast_ref(), &|_: &gtk::ProgressBar| true).unwrap();
        assert_eq!(meter.fraction(), fraction);
        assert_eq!(
            progress
                .style_context()
                .has_class("review-progress-complete"),
            fraction == 1.
        );
    };
    let feedback = |message: &str| {
        mapped_widget(board.widget.upcast_ref(), &|label: &gtk::Label| {
            label.style_context().has_class("review-feedback") && label.text().as_str() == message
        })
        .and_then(|label| label.parent().and_downcast::<gtk::Revealer>())
    };
    let next_box = || {
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
            button.label().as_deref() == Some("Next box →")
        })
    };
    let assert_flow_position = |expected| {
        let label = mapped_widget(board.widget.upcast_ref(), &|label: &gtk::Label| {
            label.style_context().has_class("flow-position")
        })
        .unwrap();
        assert_eq!(label.text().as_str(), expected);
    };
    assert_flow_position("Flow 1 of 2");
    let toolbar_next = || {
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
            button.label().as_deref() == Some("Next flow →")
                && !button
                    .parent()
                    .is_some_and(|parent| parent.style_context().has_class("map-code-footer"))
        })
        .unwrap()
    };
    assert_eq!(
        toolbar_next().tooltip_text().as_deref(),
        Some("Finish the PDF preview")
    );
    toolbar_next().clicked();
    assert_flow_position("Flow 2 of 2");
    assert!(board.navigate_flow(false));
    wait_frame();
    assert_flow_position("Flow 1 of 2");
    let footer_next = || {
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
            button.label().as_deref() == Some("Next flow →")
                && button
                    .parent()
                    .is_some_and(|parent| parent.style_context().has_class("map-code-footer"))
        })
    };
    assert!(footer_next().is_none());
    assert!(next_box().is_none());
    assert_progress("3 boxes left", "0/3", 0.);
    let action = || {
        mapped_widget(board.widget.upcast_ref(), &|label: &gtk::Label| {
            label.style_context().has_class("map-code-action")
        })
        .unwrap()
    };
    let diff = || {
        mapped_widget(board.widget.upcast_ref(), &|text: &gtk::TextView| {
            text.accessible().and_then(|a| a.name()).as_deref() == Some("Changes in this flow")
        })
        .unwrap()
    };
    assert_eq!(action().text().as_str(), first);
    crate::widgets::capture_window(&app.window, &output.join("map-and-code.png"));
    let assert_code_width = || {
        let (code, map) = (diff().allocated_width(), board.scroll.allocated_width());
        assert!(code > map, "Diff width {code}, map width {map}");
    };
    assert_code_width();
    assert!(highlighted(&diff(), "flow-current-step"));
    let view = diff();
    let buffer = view.buffer().unwrap();
    let code = buffer
        .text(&buffer.start_iter(), &buffer.end_iter(), true)
        .unwrap();
    let call = code.find("startsWith").unwrap();
    let at = buffer.iter_at_offset(code[..call].chars().count() as i32);
    let tags = buffer.tag_table().unwrap();
    assert!(at.has_tag(&tags.lookup("syntax-call").unwrap()));
    assert!(at.has_tag(&tags.lookup("add").unwrap()));
    let definition = code.find("supportsDiscount").unwrap();
    let at = buffer.iter_at_offset(code[..definition].chars().count() as i32);
    assert!(at.has_tag(&tags.lookup("syntax-definition").unwrap()));
    board.navigate_step(true);
    assert_eq!(action().text().as_str(), next);
    assert!(highlighted(&diff(), "flow-current-step"));
    let snapshot = app.context().unwrap();
    let flow_context = &snapshot["flow"];
    assert_eq!(
        flow_context["title"],
        "Read the discount hint in the price block"
    );
    assert_eq!(flow_context["focused_box"]["id"], "hint");
    assert_eq!(flow_context["focused_box"]["step"]["explanation"], next);
    assert_eq!(flow_context["focused_box"]["step"]["line"], 273);
    assert_eq!(
        flow_context["diagram"]["nodes"].as_array().unwrap().len(),
        3
    );
    assert_eq!(
        flow_context["diagram"]["edges"][0]["label"],
        "Check eligibility"
    );
    assert_eq!(snapshot["file"], files[0]);
    app.toggle_sidebar();
    wait_frame();
    assert!(app.notebook.is_mapped());
    crate::widgets::capture_window(&app.window, &output.join("map-and-code-sidebar.png"));
    assert_code_width();
    let approve = mapped_widget(board.widget.upcast_ref(), &|b: &gtk::Button| {
        b.label().as_deref() == Some("Approve box")
    })
    .unwrap();
    assert_eq!(
        approve.tooltip_text().as_deref(),
        Some("Approve this box and go to the next review item")
    );
    let press = |key: gdk::keys::Key, modifiers: ModifierType| {
        use glib::translate::{IntoGlib, ToGlibPtr};

        let event = gdk::Event::new(gdk::EventType::KeyPress);
        unsafe {
            let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none().0;
            (*raw).key.keyval = *key;
            (*raw).key.state = modifiers.into_glib();
        }
        let event = event.downcast::<gdk::EventKey>().unwrap();
        app.shortcut(&event)
    };
    let map_next = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button.label().as_deref() == Some("Next →")
    })
    .unwrap();
    let map_back = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button.label().as_deref() == Some("← Back")
    })
    .unwrap();
    assert!(!map_back.is_sensitive());
    view.grab_focus();
    assert!(press(key::Up, ModifierType::empty()));
    assert_eq!(action().text().as_str(), first);
    assert!(press(key::Down, ModifierType::empty()));
    assert_eq!(action().text().as_str(), next);
    assert!(press(key::Up, ModifierType::empty()));
    assert_eq!(action().text().as_str(), first);
    assert!(press(key::Up, ModifierType::empty()));
    assert_eq!(action().text().as_str(), first);
    let step_down = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button.tooltip_text().as_deref() == Some("Next step (↓)")
    })
    .unwrap();
    assert!(step_down.is_sensitive());
    let step_row = |text| {
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
            button.style_context().has_class("behavior-row")
                && button.accessible().and_then(|item| item.name()).as_deref() == Some(text)
        })
        .unwrap()
    };
    assert!(!step_row(first).has_tooltip());
    assert!(!step_row(next).has_tooltip());
    step_down.clicked();
    assert_eq!(action().text().as_str(), next);
    assert!(!step_row(next).has_tooltip());
    assert!(highlighted(&diff(), "flow-current-step"));
    assert!(step_down.is_sensitive());
    assert_eq!(
        step_down.tooltip_text().as_deref(),
        Some("Next review item (↓)")
    );
    step_down.clicked();
    assert_eq!(
        action().text().as_str(),
        "Check which VAT type the document uses."
    );
    assert!(press(key::Up, ModifierType::empty()));
    assert_eq!(action().text().as_str(), next);
    assert!(highlighted(&diff(), "flow-current-step"));
    assert_flow_position("Flow 1 of 2");
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("up-down-box-steps.png"));
    assert!(press(key::Right, ModifierType::empty()));
    assert_eq!(
        action().text().as_str(),
        "Check which VAT type the document uses."
    );
    assert!(highlighted(&diff(), "flow-current-step"));
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("right-arrow-next-box.png"));
    map_next.clicked();
    assert_eq!(
        action().text().as_str(),
        "Prepare the discount positions for the PDF."
    );
    assert!(map_next.is_sensitive());
    let review_file = |file| {
        assert!(board.has_evidence_focus());
        assert_eq!(board.chat_file().unwrap().path, file);
        assert!(highlighted(&diff(), "flow-current-excerpt"));
    };
    map_next.clicked();
    review_file(files[4]);
    assert_eq!(action().text().as_str(), "Localize the preview notice.");
    wait_frame();
    let card = mapped_widget(board.widget.upcast_ref(), &|card: &gtk::Box| {
        card.style_context().has_class("behavior-evidence-focused")
    })
    .unwrap();
    let (x, _) = card.translate_coordinates(&board.scroll, 0, 0).unwrap();
    assert!(x >= 0 && x + card.allocated_width() <= board.scroll.allocated_width());
    let evidence_approve = mapped_widget(card.upcast_ref(), &|button: &gtk::CheckButton| {
        button.style_context().has_class("behavior-approve")
    })
    .unwrap();
    let evidence_step = mapped_widget(card.upcast_ref(), &|button: &gtk::Button| {
        button.style_context().has_class("behavior-row")
    })
    .unwrap();
    assert!(!evidence_step.has_tooltip());
    assert!(!evidence_approve.is_active());
    for key in [key::space, key::v] {
        view.grab_focus();
        assert!(press(key, ModifierType::empty()));
        assert!(evidence_approve.is_active());
        assert_eq!(board.file_review_marker(4), "✓");
        assert!(press(key, ModifierType::empty()));
        assert!(!evidence_approve.is_active());
        assert_eq!(board.file_review_marker(4), "○");
    }
    evidence_approve.clicked();
    assert!(evidence_approve.is_active());
    assert!(approve.is_sensitive());
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("review-file-card-approved.png"));
    approve.clicked();
    assert!(!evidence_approve.is_active());
    approve.clicked();
    assert!(evidence_approve.is_active());
    evidence_approve.clicked();
    assert!(!evidence_approve.is_active());
    assert_progress("3 boxes left", "0/3", 0.);
    assert!(!evidence_step.has_tooltip());
    crate::widgets::capture_window(&app.window, &output.join("review-file-card.png"));
    assert!(press(key::Right, ModifierType::empty()));
    review_file(files[6]);
    assert!(press(key::Right, ModifierType::empty()));
    review_file(files[5]);
    assert_eq!(map_next.tooltip_text().as_deref(), Some("Next flow (→)"));
    assert!(press(key::Down, ModifierType::empty()));
    assert_flow_position("Flow 2 of 2");
    assert_eq!(action().text().as_str(), "Show the completed preview.");
    let flow_context = &app.context().unwrap()["flow"];
    assert_eq!(flow_context["title"], "Finish the PDF preview");
    assert_eq!(flow_context["diagram"]["nodes"][0]["id"], "finish");
    assert_eq!(
        map_back.tooltip_text().as_deref(),
        Some("Previous flow (←)")
    );
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("arrow-next-flow.png"));
    assert!(press(key::Up, ModifierType::empty()));
    assert_flow_position("Flow 1 of 2");
    review_file(files[5]);
    map_next.clicked();
    assert_flow_position("Flow 2 of 2");
    map_back.clicked();
    assert_flow_position("Flow 1 of 2");
    review_file(files[5]);
    for file in [files[6], files[4]] {
        assert!(press(key::Left, ModifierType::empty()));
        review_file(file);
    }
    assert!(press(key::Left, ModifierType::empty()));
    assert_eq!(
        action().text().as_str(),
        "Prepare the discount positions for the PDF."
    );
    assert!(press(key::Left, ModifierType::empty()));
    assert_eq!(
        action().text().as_str(),
        "Check which VAT type the document uses."
    );
    assert!(highlighted(&diff(), "flow-current-step"));
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("left-arrow-back.png"));
    map_back.clicked();
    assert_eq!(action().text().as_str(), first);
    assert!(!map_back.is_sensitive());
    assert!(press(key::Left, ModifierType::empty()));
    assert_flow_position("Flow 1 of 2");
    assert_eq!(action().text().as_str(), first);
    assert!(press(key::Right, ModifierType::CONTROL_MASK));
    assert_flow_position("Flow 2 of 2");
    assert_eq!(action().text().as_str(), "Show the completed preview.");
    assert!(press(key::Right, ModifierType::empty()));
    assert_eq!(action().text().as_str(), "Check which document is open.");
    assert!(!map_next.is_sensitive());
    assert!(press(key::Right, ModifierType::empty()));
    assert_flow_position("Flow 2 of 2");
    assert!(press(key::Left, ModifierType::CONTROL_MASK));
    assert_flow_position("Flow 1 of 2");
    assert_eq!(action().text().as_str(), first);
    board.navigate_step(true);
    app.pr.grab_focus();
    assert_eq!(app.window.focused_widget(), Some(app.pr.clone().upcast()));
    assert!(!press(key::space, ModifierType::empty()));
    approve.grab_focus();
    assert!(!press(key::space, ModifierType::empty()));
    view.grab_focus();
    assert!(!press(key::space, ModifierType::SHIFT_MASK));
    assert_eq!(approve.label().as_deref(), Some("Approve box"));
    assert!(press(key::space, ModifierType::empty()));
    assert_eq!(approve.label().as_deref(), Some("✓ Box approved"));
    assert_progress("2 boxes left", "1/3", 1. / 3.);
    wait_frame();
    assert!(feedback("✓ Box checked off").unwrap().reveals_child());
    crate::widgets::capture_window(&app.window, &output.join("box-approved-with-space.png"));
    next_box().unwrap().clicked();
    assert_eq!(
        action().text().as_str(),
        "Check which VAT type the document uses."
    );
    assert!(next_box().is_none());
    mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button.accessible().and_then(|item| item.name()).as_deref()
            == Some("Select box: Show the discount hint")
    })
    .unwrap()
    .clicked();
    view.grab_focus();
    assert!(press(key::v, ModifierType::empty()));
    assert_eq!(approve.label().as_deref(), Some("Approve box"));
    assert_progress("3 boxes left", "0/3", 0.);
    approve.clicked();
    assert_eq!(
        action().text().as_str(),
        "Check which VAT type the document uses."
    );
    assert_progress("2 boxes left", "1/3", 1. / 3.);
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("approved-and-advanced.png"));
    map_back.clicked();
    assert_eq!(action().text().as_str(), first);
    assert_eq!(approve.label().as_deref(), Some("✓ Box approved"));
    approve.clicked();
    assert_eq!(action().text().as_str(), first);
    assert_progress("3 boxes left", "0/3", 0.);
    let map_approve = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::CheckButton| {
        button.accessible().and_then(|item| item.name()).as_deref()
            == Some("Approve box: Show the discount hint")
    })
    .unwrap();
    for _ in 0..3 {
        map_next.clicked();
    }
    review_file(files[4]);
    map_approve.clicked();
    assert!(map_approve.is_active());
    assert_eq!(
        action().text().as_str(),
        "Check which VAT type the document uses."
    );
    assert_progress("2 boxes left", "1/3", 1. / 3.);
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("map-approval-advanced.png"));
    let viewed = mapped_widget(board.widget.upcast_ref(), &|b: &gtk::Button| {
        b.tooltip_text().as_deref() == Some("Mark all changes in this file as viewed")
    })
    .unwrap();
    let expected = if viewed.label().as_deref() == Some("✓ File viewed") {
        "Mark file viewed"
    } else {
        "✓ File viewed"
    };
    viewed.clicked();
    assert_eq!(viewed.label().as_deref(), Some(expected));

    app.toggle_sidebar();
    wait_frame();
    let single_step = || {
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
            button.accessible().and_then(|item| item.name()).as_deref()
                == Some("Check which VAT type the document uses.")
        })
        .unwrap()
    };
    double_click(&single_step());
    wait_frame();
    assert_eq!(
        action().text().as_str(),
        "Check which VAT type the document uses."
    );
    assert!(highlighted(&diff(), "flow-current-step"));
    let step = single_step();
    assert!(!step.style_context().has_class("behavior-selected"));
    let card = step.parent().unwrap();
    assert!(card.style_context().has_class("behavior-current-box"));
    assert!(card.allocated_width() >= 490);
    assert!(
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
            button.tooltip_text().as_deref() == Some("Next step (↓)")
        })
        .is_none()
    );
    crate::widgets::capture_window(&app.window, &output.join("one-step-box-zoomed.png"));
    let mut newly_approved = Vec::new();
    while let Some(button) =
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::CheckButton| {
            !button.is_active()
                && button
                    .accessible()
                    .and_then(|item| item.name())
                    .is_some_and(|name| name.starts_with("Approve box: "))
        })
    {
        assert!(newly_approved.len() < 3);
        button.set_active(true);
        assert!(button.is_active());
        newly_approved.push(button.accessible().unwrap().name().unwrap());
    }
    assert_progress("✓ All boxes reviewed", "3/3", 1.);
    assert!(next_box().is_none());
    assert!(!toolbar_next().style_context().has_class("flow-next-ready"));
    wait_frame();
    assert!(feedback("✦ All boxes checked off. File changes are next.")
        .unwrap()
        .reveals_child());
    crate::widgets::capture_window(&app.window, &output.join("flow-reviewed.png"));
    assert_flow_position("Flow 1 of 2");
    review_file(files[4]);
    assert!(press(key::space, ModifierType::empty()));
    for file in [files[6], files[5]] {
        mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
            button.label().as_deref() == Some("Next file →")
        })
        .unwrap()
        .clicked();
        review_file(file);
        assert!(press(key::space, ModifierType::empty()));
    }
    assert!(toolbar_next().style_context().has_class("flow-next-ready"));
    footer_next().unwrap().clicked();
    assert_flow_position("Flow 2 of 2");
    assert_eq!(action().text().as_str(), "Show the completed preview.");
    assert!(footer_next().is_none());
    assert!(board.navigate_flow(false));
    assert_flow_position("Flow 1 of 2");
    for name in newly_approved {
        let button = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::CheckButton| {
            button.accessible().and_then(|item| item.name()).as_ref() == Some(&name)
        })
        .unwrap();
        button.set_active(false);
    }

    let folders = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button.label().as_deref() == Some("Back to folders")
    })
    .unwrap();
    folders.clicked();
    until("folder map", 10, || !board.shows_flow());
    assert!(app.context().unwrap()["flow"].is_null());
    board.set_zoom(0.75);
    wait_frame();
    let file_title = || {
        mapped_widget(board.widget.upcast_ref(), &|title: &gtk::EventBox| {
            title
                .child()
                .and_downcast::<gtk::Label>()
                .is_some_and(|label| label.text().ends_with("generatePdfBlocks.ts"))
        })
        .unwrap()
    };
    double_click(&file_title());
    until("file zoom settled", 8, || {
        mapped_widget(board.widget.upcast_ref(), &|label: &gtk::Label| {
            label.text().starts_with("125% · Green")
        })
        .is_some()
    });
    wait_frame();
    assert_eq!(
        board.active_file().unwrap().path,
        "pdf/generatePdfBlocks.ts"
    );
    crate::widgets::capture_window(&app.window, &output.join("file-card-zoomed.png"));
    let file_viewed = || {
        mapped_widget(
            &file_title().parent().unwrap(),
            &|button: &gtk::CheckButton| button.label().as_deref() == Some("Viewed"),
        )
        .unwrap()
        .is_active()
    };
    board.scroll.grab_focus();
    assert!(!file_viewed());
    let settings = board.widget.settings().unwrap();
    let animations = settings.is_gtk_enable_animations();
    settings.set_gtk_enable_animations(false);
    assert!(press(key::space, ModifierType::empty()));
    wait_frame();
    assert!(file_viewed());
    let toast = feedback("✓ File checked off").unwrap();
    assert!(toast.reveals_child());
    assert_eq!(toast.transition_duration(), 0);
    crate::widgets::capture_window(&app.window, &output.join("file-reviewed.png"));
    until("confirmation dismisses itself", 4, || {
        !toast.reveals_child()
    });
    settings.set_gtk_enable_animations(animations);
    double_click(&file_title());
    assert!(press(key::v, ModifierType::empty()));
    wait_frame();
    assert!(!file_viewed());
    app.views.remove(&board.widget);
    app.cancel.replace(Some(Arc::new(AtomicBool::new(false))));
    app.draw_map(
        &review,
        Some(&serde_json::to_vec(&bundle).unwrap()),
        false,
        None,
    );
    assert!(app.board.borrow().as_ref().unwrap().navigate_flow(true));
    let current = app.board.borrow().clone().unwrap();
    current.navigate_step(true);
    let saved = current.chat_flow_context().unwrap();
    assert_eq!(saved["title"], "Finish the PDF preview");
    assert_eq!(saved["focused_box"]["id"], "check-preview");
    app.views.remove(&current.widget);
    app.cancel.replace(Some(Arc::new(AtomicBool::new(false))));
    app.draw_map(
        &review,
        Some(&serde_json::to_vec(&bundle).unwrap()),
        false,
        None,
    );
    let reopened = app
        .board
        .borrow()
        .clone()
        .unwrap()
        .chat_flow_context()
        .unwrap();
    assert_eq!(reopened["title"], saved["title"]);
    assert_eq!(reopened["focused_box"], saved["focused_box"]);
    until("show the resumed review", 5, || app.map_visible());
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("review-resumed.png"));
    app.window.unmaximize();
    until("restore the Review window", 5, || {
        !app.window.is_maximized()
    });
    wait_frame();
    crate::widgets::capture_window(&app.window, &output.join("review-window-restored.png"));
}

#[test]
#[ignore = "requires a visible desktop, authorized live PR/Pi, and isolated state"]
fn review_by_flow() {
    let number = std::env::var("CODE_FLOW_BENCH_PR").expect("Set CODE_FLOW_BENCH_PR");
    let _ = number.parse::<u64>().unwrap();
    let artifacts = PathBuf::from(
        std::env::var_os("CODE_FLOW_BENCH_OUTPUT").expect("Set CODE_FLOW_BENCH_OUTPUT"),
    );
    assert!(
        std::env::var_os("XDG_STATE_HOME").is_some(),
        "Use a separate benchmark state directory"
    );
    fs::create_dir_all(&artifacts).unwrap();
    let state = backend::state_dir();
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("help-seen"), []).unwrap();
    gtk::init().unwrap();
    let app = App::new(crate::theme::Appearance::new(true));
    let photo = |stage| {
        crate::widgets::capture_window(
            &app.window,
            &artifacts.join(format!("pr-{number}-{stage}.png")),
        )
    };
    app.start();
    assert!(!app.notebook.is_visible(), "Sidebar should start hidden");
    app.toggle_sidebar();
    assert!(app.notebook.is_visible());
    app.toggle_sidebar();
    assert!(!app.notebook.is_visible());
    until("branch refresh", 100, || !app.refreshing.get());
    app.mode.set_active(Some(1));
    app.pr.set_text(&number);
    app.pr.emit_activate();
    until("PR overview", 100, || !app.working.get());
    assert!(
        app.flows.is_visible() && app.flows.is_sensitive(),
        "{}",
        app.status.text()
    );
    let frame = Instant::now();
    until("paint overview", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    photo("overview");
    app.toggle_sidebar();
    let frame = Instant::now();
    until("paint sidebar", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    photo("sidebar");
    app.toggle_sidebar();
    let clicked = Instant::now();
    app.flows.clicked();
    let anchor = || {
        app.board.borrow().as_ref().and_then(|b| {
            mapped_widget(b.widget.upcast_ref(), &|btn: &gtk::Button| {
                btn.is_sensitive()
                    && btn
                        .tooltip_text()
                        .is_some_and(|s| s.starts_with("Inspect ") && s.contains(" · "))
            })
        })
    };
    until("first clickable graph", 400, || {
        anchor().is_some() || app.cancel.borrow().is_none()
    });
    assert!(anchor().is_some(), "{}", app.status.text());
    let first = clicked.elapsed();
    let board = app
        .board
        .borrow()
        .as_ref()
        .expect("No review canvas")
        .clone();
    assert!(board.shows_box_graph(), "{}", app.status.text());
    let pending_at_first = app.stop_tracing.is_visible();
    until("allocate graph viewport", 10, || {
        board.scroll.hadjustment().page_size() > 300.
    });
    // Preserve readable type rather than squeezing a deep trace onto one screen.
    board.set_zoom(0.85);
    let frame = Instant::now();
    until("paint", 3, || frame.elapsed() >= Duration::from_millis(350));
    photo("first");
    let source = || {
        mapped_widget(board.widget.upcast_ref(), &|v: &gtk::TextView| {
            v.buffer().is_some_and(|b| b.char_count() > 0)
                && v.accessible()
                    .is_some_and(|item| item.name().as_deref() == Some("Changes in this flow"))
        })
    };
    until("first step is highlighted in the changes list", 10, || {
        source().is_some_and(|view| highlighted(&view, "flow-current-step"))
    });
    let source_view = source().unwrap();
    let viewport_width = board.scroll.allocated_width();
    let (source_x, _) = source_view
        .translate_coordinates(&board.scroll, 0, 0)
        .unwrap();
    assert!(
        source_x >= viewport_width,
        "Step code should be to the right of the diagram"
    );
    let proportion = f64::from(viewport_width) / f64::from(board.widget.allocated_width());
    assert!(
        (0.55..=0.65).contains(&proportion),
        "Diagram width fraction: {proportion}"
    );
    anchor().expect("Clickable source statement").clicked();
    assert_eq!(source().unwrap(), source_view);
    assert!(highlighted(&source_view, "flow-current-step"));
    let buffer = source().unwrap().buffer().unwrap();
    let evidence = || {
        buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), true)
            .unwrap()
    };
    let before = evidence();
    let focus = board.active_file().map(|f| f.path.clone());
    until("all diagrams", 1300, || app.cancel.borrow().is_none());
    let complete = clicked.elapsed();
    assert!(!app.diagrams.is_visible(), "{}", app.status.text());
    assert!(
        Rc::ptr_eq(app.board.borrow().as_ref().unwrap(), &board),
        "Reader's canvas was replaced"
    );
    assert!(board.shows_box_graph());
    assert_eq!(source().unwrap().buffer().unwrap(), buffer);
    assert_eq!(evidence(), before);
    assert_eq!(focus, board.active_file().map(|f| f.path.clone()));
    let approve = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::CheckButton| {
        button
            .accessible()
            .and_then(|item| item.name())
            .is_some_and(|name| name.starts_with("Approve changes in "))
            && !button.is_active()
    })
    .expect("An unapproved file block");
    let name = approve.accessible().unwrap().name().unwrap();
    let file = name.strip_prefix("Approve changes in ").unwrap();
    let patch_prefix = format!("Show patch in {file} at ");
    let patch = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button
            .accessible()
            .and_then(|item| item.name())
            .is_some_and(|name| name.starts_with(&patch_prefix) && name.contains("@@ "))
    })
    .expect("A patch in the unapproved block");
    let flow_approval = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::CheckButton| {
        button
            .accessible()
            .and_then(|item| item.name())
            .is_some_and(|name| name.starts_with("Approve box: "))
    })
    .unwrap();
    let was_approved = flow_approval.is_active();
    patch.clicked();
    assert!(
        highlighted(&source_view, "flow-current-excerpt"),
        "The matching patch line must be highlighted"
    );
    let mut row = buffer.iter_at_mark(&buffer.get_insert().unwrap());
    row.set_line_offset(0);
    assert!(
        matches!(row.char(), Some('+' | '-')),
        "Scroll to the changed line, not just the hunk header"
    );
    let frame = Instant::now();
    until("paint evidence highlight", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    photo("evidence-highlight");
    let mut end = row;
    end.forward_to_line_end();
    buffer.select_range(&end, &row);
    let selected = board
        .selection()
        .expect("The right-hand code selection attaches to chat");
    assert_eq!(selected.path, file);
    let scroll = source_view
        .parent()
        .unwrap()
        .downcast::<gtk::ScrolledWindow>()
        .unwrap();
    let scrollbar = scroll.vadjustment();
    let saved_scroll = scrollbar.value();
    scrollbar.set_value((saved_scroll + 140.).min(scrollbar.upper() - scrollbar.page_size()));
    assert_eq!(board.selection().unwrap().text, selected.text);
    scrollbar.set_value(saved_scroll);
    #[cfg(windows)]
    {
        let selected = drag_code_past_viewport(&source_view, &row, || board.selection());
        assert_eq!(selected.path, file);
        assert!(selected.last - selected.first >= 35);
        photo("long-code-selection");
    }
    app.toggle_sidebar();
    until("chat is ready for the focused patch", 5, || {
        mapped_widget(app.notebook.upcast_ref(), &|button: &gtk::Button| {
            button.label().as_deref() == Some("Send") && button.is_sensitive()
        })
        .is_some()
    });
    for label in ["Ask", "Prepare edit"] {
        assert!(
            mapped_widget(app.notebook.upcast_ref(), &|button: &gtk::Button| {
                button.label().as_deref() == Some(label)
            })
            .is_none()
        );
    }
    let frame = Instant::now();
    until("paint chat controls", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    photo("unified-chat");
    for label in ["Review selected code", "Other changes · 8 files"] {
        assert!(
            mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
                button.label().as_deref() == Some(label)
            })
            .is_none()
        );
    }
    app.toggle_sidebar();
    board.toggle_viewed();
    assert!(approve.is_active());
    assert_eq!(
        flow_approval.is_active(),
        was_approved,
        "V in a file block must not toggle a flow box"
    );

    let approve = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::CheckButton| {
        button
            .accessible()
            .and_then(|item| item.name())
            .is_some_and(|name| name.starts_with("Approve changes in "))
            && !button.is_active()
    })
    .expect("Another unapproved file block");
    let name = approve.accessible().unwrap().name().unwrap();
    let select_name = name.replacen("Approve changes in ", "Select changes in ", 1);
    let select = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::ToggleButton| {
        button.accessible().and_then(|item| item.name()).as_deref() == Some(select_name.as_str())
    })
    .expect("A file block selection control");
    assert_eq!(select.allocated_width(), select.allocated_height());
    select.clicked();
    let batch = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button.label().as_deref() == Some("Approve selected (1)")
    })
    .expect("Group approval control");
    assert!(batch.is_sensitive());
    let frame = Instant::now();
    until("paint selection", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    photo("selected");
    board.toggle_viewed();
    assert!(approve.is_active());
    let frame = Instant::now();
    until("paint approval", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    photo("ready");
    let folders = mapped_widget(board.widget.upcast_ref(), &|button: &gtk::Button| {
        button.label().as_deref() == Some("Back to folders")
    })
    .expect("Folder map button");
    folders.clicked();
    until("folder map", 20, || !board.shows_flow());
    let frame = Instant::now();
    until("paint folder map", 10, || {
        frame.elapsed() >= Duration::from_millis(550)
    });
    photo("folders");
    eprintln!("DESKTOP_BENCH pr={number} files={} first_ms={} complete_ms={} pending_at_first={pending_at_first}",
        board.files().len(), first.as_millis(), complete.as_millis());
}

#[test]
#[ignore = "requires a visible desktop, authorized live PR, and isolated state"]
fn offer_refresh_for_a_stale_review() {
    let number = std::env::var("CODE_FLOW_BENCH_PR").expect("Set CODE_FLOW_BENCH_PR");
    let output = PathBuf::from(
        std::env::var_os("CODE_FLOW_BENCH_OUTPUT").expect("Set CODE_FLOW_BENCH_OUTPUT"),
    );
    assert!(std::env::var_os("XDG_STATE_HOME").is_some());
    fs::create_dir_all(&output).unwrap();
    let state = backend::state_dir();
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("help-seen"), []).unwrap();
    gtk::init().unwrap();
    let app = App::new(crate::theme::Appearance::new(true));
    app.start();
    until("branch refresh", 100, || !app.refreshing.get());
    app.mode.set_active(Some(1));
    app.pr.set_text(&number);
    app.pr.emit_activate();
    until("PR overview", 100, || !app.working.get());
    app.diff.clicked();
    until("PR diff map", 100, || {
        app.map_visible() && app.cancel.borrow().is_none()
    });
    if !app.notebook.is_visible() {
        app.toggle_sidebar();
    }
    app.notebook.set_current_page(Some(0));
    let find_input = || {
        mapped_widget(app.notebook.upcast_ref(), &|entry: &gtk::Entry| {
            entry.placeholder_text().as_deref() == Some("Describe a change to the selected code…")
        })
    };
    until("show the review chat", 5, || find_input().is_some());
    let frame = Instant::now();
    until("lay out the open sidebar", 3, || {
        frame.elapsed() >= Duration::from_millis(250)
    });
    let board = app.board.borrow().clone().unwrap();
    let (number, current) = app.current_pr_revision().unwrap();
    let viewport = board.scroll.vadjustment().value();
    let mut stale = current.clone();
    stale.base = "0".repeat(40);
    app.review_base.replace(stale.base.clone());
    let input = find_input().unwrap();
    let ask = mapped_widget(app.notebook.upcast_ref(), &|button: &gtk::Button| {
        button.label().as_deref() == Some("Ask")
    })
    .unwrap();
    let draft = "Keep this question until I refresh.";
    input.set_text(draft);
    let notice = &app.refresh_notice;
    app.check_pr_revision();
    until("detect stale PR without a chat request", 30, || {
        notice.popover.is_mapped()
    });
    let frame = Instant::now();
    until("paint refresh notice", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    crate::widgets::capture_window(&app.window, &output.join("pr-update-available.png"));
    let later = mapped_widget(notice.popover.upcast_ref(), &|button: &gtk::Button| {
        button.label().as_deref() == Some("Refresh later")
    })
    .unwrap();
    later.clicked();
    until("dismiss refresh notice", 3, || !notice.popover.is_mapped());
    assert_eq!(input.text(), draft);
    assert!(app.map_visible());
    assert!(Rc::ptr_eq(app.board.borrow().as_ref().unwrap(), &board));
    assert_eq!(board.scroll.vadjustment().value(), viewport);
    assert_eq!(
        app.refresh_button.label().as_deref(),
        Some("Refresh available")
    );
    ask.clicked();
    until("finish checking the question's revision", 30, || {
        !app.chatting.get()
    });
    let stale_message = || {
        mapped_widget(app.notebook.upcast_ref(), &|label: &gtk::Label| {
            label.text() == "Refresh this PR before using chat."
        })
    };
    assert!(stale_message().is_some());
    assert_eq!(
        input.text(),
        draft,
        "Keep the unsent question on a stale review"
    );
    assert!(
        !notice.popover.is_mapped(),
        "A deferred notice stays dismissed"
    );
    app.observe_pr_revision(number, stale, current.clone());
    assert!(
        !notice.popover.is_mapped(),
        "Do not repeat a deferred notice for the same update"
    );
    app.refresh_button.clicked();
    until("reopen the deferred notice", 3, || {
        notice.popover.is_mapped()
    });
    notice.now.clicked();
    until("refresh the comparison", 45, || !app.refreshing.get());
    assert_eq!(app.current_pr_revision(), Some((number, current)));
    assert_eq!(app.refresh_button.label().as_deref(), Some("Refresh"));
    assert_eq!(input.text(), draft);
    assert!(stale_message().is_none());
    let frame = Instant::now();
    until("paint refreshed review", 3, || {
        frame.elapsed() >= Duration::from_millis(350)
    });
    crate::widgets::capture_window(&app.window, &output.join("pr-review-refreshed.png"));
}

#[cfg(windows)]
fn drag_code_past_viewport(
    view: &gtk::TextView,
    start: &gtk::TextIter,
    selection: impl Fn() -> Option<crate::canvas::Selection>,
) -> crate::canvas::Selection {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
        fn GetSystemMetrics(index: i32) -> i32;
    }
    struct ReleaseMouse;
    impl Drop for ReleaseMouse {
        fn drop(&mut self) {
            unsafe { mouse_event(4, 0, 0, 0, 0) };
        }
    }
    let text_window = gtk::prelude::TextViewExt::window(view, gtk::TextWindowType::Text).unwrap();
    let (_, left, top) = text_window.origin();
    // GDK rebases its virtual desktop to (0, 0). Win32 uses the primary monitor.
    let (screen_left, screen_top) = unsafe { (GetSystemMetrics(76), GetSystemMetrics(77)) };
    let scale = view.scale_factor();
    let line = view.iter_location(start);
    let (x, y) = view.buffer_to_window_coords(
        gtk::TextWindowType::Text,
        line.x(),
        line.y() + line.height() / 2,
    );
    let move_to = |x, y| {
        assert_ne!(
            unsafe {
                SetCursorPos(
                    screen_left + (left + x) * scale,
                    screen_top + (top + y) * scale,
                )
            },
            0
        );
    };
    let wait_frame = || {
        let frame = Instant::now();
        until("process pointer events", 3, || {
            frame.elapsed() >= Duration::from_millis(120)
        });
    };
    let buffer = view.buffer().unwrap();
    let bottom = text_window.height();
    assert!((0..bottom).contains(&y), "start line must be visible");
    let scroll = view.vadjustment().unwrap();
    let original_top = scroll.value();
    let last_visible = view
        .line_at_y(view.visible_rect().y() + bottom - 1)
        .0
        .line();
    move_to(x + 12, y);
    unsafe { mouse_event(2, 0, 0, 0, 0) };
    let held = ReleaseMouse;
    wait_frame();
    move_to(x + 80, bottom + 12);
    until("drag past the original viewport", 5, || {
        scroll.value() > original_top + 100.
            && buffer.selection_bounds().is_some_and(|(first, last)| {
                first.line() == start.line() && last.line() > last_visible + 5
            })
    });
    drop(held);
    wait_frame();
    let selected = selection().expect("Long drag attaches to chat");
    let stopped_at = scroll.value();
    wait_frame();
    assert_eq!(scroll.value(), stopped_at);
    assert_eq!(selection().unwrap().text, selected.text);
    scroll.set_value(original_top);
    wait_frame();
    assert_eq!(selection().unwrap().text, selected.text);
    scroll.set_value(stopped_at);
    wait_frame();
    selected
}
