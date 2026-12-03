//! Assembles the sidebar tabs and adapts chat events to the review shell.
use super::*;

impl App {
    pub(super) fn mount_sidebar(self: &Rc<Self>) {
        let app = self;
        let weak = Rc::downgrade(app);
        let weak_busy = weak.clone();
        let weak_revision = weak.clone();
        let sidebar = Sidebar::new(
            app.root.clone(),
            move || {
                weak.upgrade()
                    .ok_or_else(|| "Review closed.".to_string())?
                    .context()
            },
            move |busy| {
                if let Some(app) = weak_busy.upgrade() {
                    app.chatting.set(busy);
                    app.sync_busy();
                }
            },
            move |number, displayed, latest| {
                if let Some(app) = weak_revision.upgrade() {
                    app.observe_pr_revision(number, displayed, latest);
                }
            },
        );
        let files = scroll(&app.file_list);
        files.set_size_request(320, -1);
        for (page, title) in [
            (sidebar.chat.upcast_ref::<gtk::Widget>(), "Chat"),
            (files.upcast_ref(), "Files"),
            (sidebar.conversations.upcast_ref(), "Conversations"),
            (sidebar.notes.upcast_ref(), "Notes"),
        ] {
            app.notebook
                .append_page(page, Some(&gtk::Label::new(Some(title))));
        }
        let _ = app.sidebar.set(sidebar);
    }

    pub(super) fn refresh_files(&self) {
        clear(&self.file_list);
        let board = self.board.borrow();
        if let Some(board) = board.as_ref().filter(|_| self.map_visible()) {
            let mut files = board.files().iter().enumerate().collect::<Vec<_>>();
            files.sort_by(|(_, a), (_, b)| a.path.cmp(&b.path));
            for (index, file) in files {
                let path = file.path.clone();
                let name = label(&format!("{} {path}", board.file_review_marker(index)), &[]);
                name.set_ellipsize(pango::EllipsizeMode::Middle);
                let btn = gtk::Button::new();
                crate::theme::style(&btn, "file-row");
                btn.set_tooltip_text(Some(&path));
                btn.add(&name);
                btn.connect_clicked(clone!(@weak board => move |_| board.jump_to_file(&path)));
                self.file_list.pack_start(&btn, false, false, 0);
            }
        } else {
            self.file_list.pack_start(
                &gtk::Label::new(Some("Open the diff map to browse files.")),
                false,
                false,
                8,
            );
        }
        self.file_list.show_all();
    }
}
