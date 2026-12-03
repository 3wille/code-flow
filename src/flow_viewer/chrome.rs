//! Native window and toolbar for the standalone flow viewer.
use super::*;

pub(super) struct ViewerChrome {
    pub(super) window: gtk::Window,
    pub(super) query: gtk::SearchEntry,
    pub(super) diff: gtk::Button,
    pub(super) search: gtk::Button,
    pub(super) example: gtk::Button,
    pub(super) open: gtk::Button,
    pub(super) collapse: gtk::Button,
    pub(super) legend: gtk::Box,
    pub(super) notice: gtk::Label,
    pub(super) area: gtk::DrawingArea,
    pub(super) scroll: gtk::ScrolledWindow,
}

impl ViewerChrome {
    pub(super) fn new() -> Self {
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_default_size(1320, 820);
        let body = vbox(10);
        body.set_margin(16);
        window.add(&body);
        let bar = hbox(8);
        body.pack_start(&bar, false, false, 0);
        let query = gtk::SearchEntry::new();
        query.set_placeholder_text(Some("Function name…"));
        bar.pack_start(&query, true, true, 0);
        let diff = button("PR diff overview");
        let search = button("Find function");
        let example = button("Publish example");
        let open = button("Open flow JSON");
        let collapse = button("Collapse all");
        for item in [&diff, &search, &example, &open, &collapse] {
            bar.pack_start(item, false, false, 0);
        }
        let legend = hbox(8);
        body.pack_start(&legend, false, false, 0);
        legend.pack_start(&label("→ Continue at the same depth     ↓ Drill into a function     ⇡ Dashed: return to its caller",&[]),false,false,0);
        let notice = label("", &[]);
        notice.set_line_wrap(true);
        body.pack_start(&notice, false, false, 0);
        let area = gtk::DrawingArea::new();
        area.set_can_focus(true);
        area.add_events(
            gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK
                | gdk::EventMask::POINTER_MOTION_MASK
                | gdk::EventMask::SCROLL_MASK
                | gdk::EventMask::SMOOTH_SCROLL_MASK,
        );
        let scroll = scroll(&area);
        body.pack_start(&scroll, true, true, 0);
        body.pack_start(&label("Click a card to expand/collapse. Click its blue filename to open Zed. Scroll horizontally for long paths. No files are changed.",&[]),false,false,0);
        Self {
            window,
            query,
            diff,
            search,
            example,
            open,
            collapse,
            legend,
            notice,
            area,
            scroll,
        }
    }
}
