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

#[test]
#[ignore = "requires a visible desktop, authorized live PR/Pi, and isolated state"]
fn review_by_flow() {
    use gdk::prelude::WindowExtManual;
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
    app.start();
    app.window.maximize();
    app.notebook.hide();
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
    let photo = |stage| {
        let window = app.window.window().unwrap();
        let pixels = window
            .pixbuf(0, 0, window.width(), window.height())
            .unwrap();
        pixels
            .savev(
                artifacts.join(format!("pr-{number}-{stage}.png")),
                "png",
                &[],
            )
            .unwrap();
    };
    until("allocate graph viewport", 10, || {
        board.scroll.hadjustment().page_size() > 300.
    });
    // Preserve readable type rather than squeezing a deep trace onto one screen.
    board.set_zoom(0.85);
    let frame = Instant::now();
    until("paint", 3, || frame.elapsed() >= Duration::from_millis(350));
    photo("first");
    anchor().expect("Clickable source statement").clicked();
    let source = || {
        mapped_widget(board.widget.upcast_ref(), &|v: &gtk::TextView| {
            v.buffer().is_some_and(|b| b.char_count() > 0)
        })
    };
    until("source inspector", 10, || source().is_some());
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
    photo("ready");
    eprintln!("DESKTOP_BENCH pr={number} files={} first_ms={} complete_ms={} pending_at_first={pending_at_first}",
        board.files().len(), first.as_millis(), complete.as_millis());
}
