//! Modifier-click navigation from the changed code without moving the review.
use super::diff_syntax;
use crate::{
    backend::{self, definition::Definition},
    widgets,
};
use gtk::prelude::*;
use std::{cell::Cell, rc::Rc};

pub(super) struct SourceLocation {
    pub path: String,
    pub line: usize,
    pub column: usize,
}

pub(super) fn gesture(view: &gtk::TextView) -> gtk::GestureMultiPress {
    let press = gtk::GestureMultiPress::new(view);
    press.set_button(1);
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    press
}

pub(super) fn bind(
    press: &gtk::GestureMultiPress,
    view: &gtk::TextView,
    head: String,
    location: impl Fn(&gtk::TextIter) -> Option<SourceLocation> + 'static,
) {
    let busy = Rc::new(Cell::new(false));
    let serial = Rc::new(Cell::new(0_u64));
    view.connect_unmap(glib::clone!(@strong serial, @strong busy => move |_| {
        serial.set(serial.get().wrapping_add(1));
        busy.set(false);
    }));
    press.connect_pressed(glib::clone!(@weak view => move |press, count, x, y| {
        if count != 1 { return; }
        let Some(event) = press.last_event(press.current_sequence().as_ref()) else { return };
        let modifier = if cfg!(target_os = "macos") {
            gdk::ModifierType::META_MASK | gdk::ModifierType::SUPER_MASK
        } else {
            gdk::ModifierType::CONTROL_MASK
        };
        if !event.state().is_some_and(|s| s.intersects(modifier))
            || event.window() != gtk::prelude::TextViewExt::window(&view, gtk::TextWindowType::Text)
        {
            return;
        }
        let (x, y) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let Some((at, _)) = view.iter_at_position(x, y) else { return };
        if !at.char().is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$')) {
            return;
        }
        let Some(target) = location(&at) else { return };
        if !press.set_state(gtk::EventSequenceState::Claimed) || busy.replace(true) {
            return;
        }
        let request = serial.get();
        let root = backend::review_root();
        let lookup_root = root.clone();
        let head = head.clone();
        let busy = busy.clone();
        let serial = serial.clone();
        let progress = gtk::Popover::new(Some(&view));
        progress.set_modal(false);
        let status = widgets::label("Finding definition…", &[]);
        status.set_margin(10);
        progress.add(&status);
        status.show();
        let (x, y) = view.buffer_to_window_coords(gtk::TextWindowType::Widget, x, y);
        progress.set_pointing_to(&gdk::Rectangle::new(x, y, 1, 16));
        progress.popup();
        glib::MainContext::default().spawn_local(glib::clone!(@weak view => async move {
            let result = gio::spawn_blocking(move || backend::definition::lookup(
                &lookup_root, &head, &target.path, target.line, target.column
            )).await;
            progress.popdown();
            if request != serial.get() { return; }
            busy.set(false);
            let Some(parent) = view.toplevel().and_downcast::<gtk::Window>() else { return };
            match result {
                Ok(Ok(Some(found))) => show_definition(&parent, root, found),
                Ok(Ok(None)) => show_message(&parent, "No definition was found in the review checkout."),
                Ok(Err(message)) => show_message(&parent, &message),
                Err(_) => show_message(&parent, "The definition lookup stopped unexpectedly."),
            }
        }));
    }));
}

fn show_definition(parent: &gtk::Window, root: std::path::PathBuf, found: Definition) {
    let dialog = gtk::Dialog::with_buttons(
        Some("Go to definition"),
        Some(parent),
        gtk::DialogFlags::DESTROY_WITH_PARENT,
        &[
            ("Open in Zed", gtk::ResponseType::Apply),
            ("Close", gtk::ResponseType::Close),
        ],
    );
    dialog.set_default_size(850, 580);
    let content = dialog.content_area();
    let heading = widgets::label(
        &format!("{} · {}:{}", found.name, found.path, found.line),
        &["flow-changes-title"],
    );
    heading.set_margin(10);
    heading.set_selectable(true);
    content.pack_start(&heading, false, false, 0);
    let view = widgets::read_only_code();
    view.set_left_margin(10);
    view.set_right_margin(10);
    view.set_pixels_below_lines(2);
    let style = crate::theme::provider("textview { font-size: 14px; }");
    view.style_context()
        .add_provider(&style, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    let buffer = view.buffer().unwrap();
    let source = widgets::display_text(&found.source);
    buffer.set_text(&source);
    diff_syntax::style(&view);
    diff_syntax::apply(&buffer, diff_syntax::source_spans(&found.path, &source));
    let start = buffer.iter_at_line(found.line.saturating_sub(1));
    let mut end = start;
    end.forward_to_line_end();
    let tag = gtk::TextTag::new(Some("definition-line"));
    tag.set_paragraph_background_rgba(Some(&crate::theme::color(&view, "flow_step_bg")));
    view.connect_style_updated(glib::clone!(@strong tag => move |view| {
        diff_syntax::style(view);
        let color = crate::theme::color(view, "flow_step_bg");
        if tag.paragraph_background_rgba() != Some(color) {
            tag.set_paragraph_background_rgba(Some(&color));
        }
    }));
    buffer.tag_table().unwrap().add(&tag);
    buffer.apply_tag(&tag, &start, &end);
    buffer.place_cursor(&start);
    content.pack_start(&widgets::scroll(&view), true, true, 0);
    dialog.connect_response(move |dialog, response| {
        if response == gtk::ResponseType::Apply {
            let root = root.clone();
            let path = found.path.clone();
            let line = found.line as u32;
            let column = found.column as u32;
            glib::MainContext::default().spawn_local(glib::clone!(@weak dialog => async move {
                if let Ok(Err(message)) = gio::spawn_blocking(move || backend::open_in_zed(&root, &path, Some(line), Some(column))).await {
                    show_message(dialog.upcast_ref(), &message);
                }
            }));
        } else {
            dialog.close();
        }
    });
    dialog.show_all();
    view.scroll_to_mark(&buffer.get_insert().unwrap(), 0., true, 0., 0.25);
}

fn show_message(parent: &gtk::Window, text: &str) {
    let dialog = gtk::MessageDialog::new(
        Some(parent),
        gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Info,
        gtk::ButtonsType::Close,
        widgets::display_text(text).as_ref(),
    );
    dialog.set_title("Go to definition");
    dialog.connect_response(|dialog, _| dialog.close());
    dialog.show();
}

#[cfg(test)]
#[test]
#[ignore = "requires a visible GTK desktop and the TypeScript compiler"]
fn modifier_click_opens_a_definition_window() {
    use glib::translate::{IntoGlib, ToGlibPtr};
    use std::{
        fs,
        path::PathBuf,
        time::{Duration, Instant},
    };

    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path();
    let git = |args: &[&str]| backend::run(root, "git", args, None).unwrap();
    let source = "export function calculate(rate: number) {\n  const total = rate * 42;\n  return total;\n}\ncalculate(5);\n";
    git(&["init", "-q"]);
    fs::write(root.join("main.ts"), source).unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Code Flow",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "Fixture",
    ]);
    let head = String::from_utf8(git(&["rev-parse", "HEAD"]))
        .unwrap()
        .trim()
        .to_owned();
    let saved_root = std::env::var_os("CODE_FLOW_REVIEW_ROOT");
    let saved_state = std::env::var_os("XDG_STATE_HOME");
    std::env::set_var("CODE_FLOW_REVIEW_ROOT", root);
    std::env::set_var("XDG_STATE_HOME", root.join("state"));

    gtk::init().unwrap();
    let appearance = crate::theme::Appearance::new(true);
    let parent = gtk::Window::new(gtk::WindowType::Toplevel);
    parent.set_widget_name("code-flow-review");
    parent.set_default_size(580, 280);
    let view = widgets::read_only_code();
    view.buffer().unwrap().set_text(source);
    parent.add(&view);
    let gesture = gesture(&view);
    bind(&gesture, &view, head, |iter| {
        Some(SourceLocation {
            path: "main.ts".into(),
            line: iter.line() as usize + 1,
            column: iter.line_offset() as usize + 1,
        })
    });
    parent.show_all();
    let spin = |ms| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    spin(250);
    let text_window = gtk::prelude::TextViewExt::window(&view, gtk::TextWindowType::Text).unwrap();
    let iter = view.buffer().unwrap().iter_at_line_offset(4, 2);
    let rect = view.iter_location(&iter);
    let (x, y) = view.buffer_to_window_coords(
        gtk::TextWindowType::Text,
        rect.x(),
        rect.y() + rect.height() / 2,
    );
    let (_, root_x, root_y) = text_window.origin();
    let seat = text_window.display().default_seat().unwrap();
    for kind in [gdk::EventType::ButtonPress, gdk::EventType::ButtonRelease] {
        let mut event = gdk::Event::new(kind);
        unsafe {
            let raw: *mut gdk::ffi::GdkEvent = event.to_glib_none().0;
            let button = &mut (*raw).button;
            button.window = text_window.to_glib_full();
            button.button = 1;
            button.send_event = 1;
            button.x = f64::from(x);
            button.y = f64::from(y);
            button.x_root = f64::from(root_x + x);
            button.y_root = f64::from(root_y + y);
            button.state = (if cfg!(target_os = "macos") {
                gdk::ModifierType::META_MASK
            } else {
                gdk::ModifierType::CONTROL_MASK
            })
            .into_glib();
        }
        event.set_device(seat.pointer().as_ref());
        event.set_source_device(seat.pointer().as_ref());
        gtk::main_do_event(&mut event);
    }

    let start = Instant::now();
    let dialog = loop {
        if let Some(window) = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
            .find(|window| {
                window.is_mapped() && window.title().as_deref() == Some("Go to definition")
            })
        {
            break window;
        }
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "Definition window did not appear"
        );
        spin(20);
    };
    assert!(
        !dialog.is::<gtk::MessageDialog>(),
        "Expected a definition, not an error dialog"
    );
    assert!(parent.is_visible());
    spin(240);
    if let Some(output) = std::env::var_os("CODE_FLOW_BENCH_OUTPUT").map(PathBuf::from) {
        fs::create_dir_all(&output).unwrap();
        widgets::capture_window(&dialog, &output.join("definition-dark.png"));
        appearance.toggle(|| {}).set_active(true);
        spin(240);
        widgets::capture_window(&dialog, &output.join("definition-light.png"));
    }
    dialog.close();
    parent.close();
    if let Some(value) = saved_root {
        std::env::set_var("CODE_FLOW_REVIEW_ROOT", value);
    } else {
        std::env::remove_var("CODE_FLOW_REVIEW_ROOT");
    }
    if let Some(value) = saved_state {
        std::env::set_var("XDG_STATE_HOME", value);
    } else {
        std::env::remove_var("XDG_STATE_HOME");
    }
}
