// ADR: Sam-ADR-008
// ADR: Sam-ADR-009
//! Full-window startup screen shown after sign-in. It loads the signed-in
//! User's Imported repositories off the UI thread and hands over to the Main
//! window. No Repository scan runs here.

use std::path::PathBuf;

use gpui::{
    Context, EventEmitter, FontWeight, IntoElement, Render, Task, Window, div, prelude::*, px,
};

use crate::{
    features::saved_repositories::{self, Loaded},
    theme,
};

pub const LOADING_LABEL: &str = "Loading saved repositories";

pub enum StartupEvent {
    /// The saved list is read; the Main window can open.
    Loaded(Loaded),
}

pub struct StartupView {
    _load: Task<()>,
}

impl EventEmitter<StartupEvent> for StartupView {}

impl StartupView {
    /// Starts reading the saved list for `email`.
    ///
    /// Args:
    ///     directory: The app data folder, or `None` when it cannot be resolved;
    ///         then the list is empty.
    ///     email: The signed-in User's email.
    pub fn new(directory: Option<PathBuf>, email: String, cx: &mut Context<Self>) -> Self {
        let reading = cx.background_spawn(async move {
            match directory {
                Some(directory) => saved_repositories::load(&directory, &email),
                None => Loaded::default(),
            }
        });
        let load = cx.spawn(async move |this, cx| {
            let loaded = reading.await;
            let _ = this.update(cx, |_, cx| cx.emit(StartupEvent::Loaded(loaded)));
        });
        Self { _load: load }
    }
}

impl Render for StartupView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap_6()
            .bg(theme::bg())
            .text_color(theme::text())
            .child(crate::assets::brand_mark(120.0))
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child("Provenance"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(16.0)).text_color(theme::accent()).child("●"))
                    .child(LOADING_LABEL),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, fs, rc::Rc};

    use gpui::{Entity, TestAppContext};
    use tempfile::TempDir;

    use super::*;
    use crate::features::saved_repositories::SavedRepository;

    fn record_loaded(
        view: &Entity<StartupView>,
        cx: &mut TestAppContext,
    ) -> Rc<RefCell<Vec<Loaded>>> {
        let received = Rc::new(RefCell::new(Vec::new()));
        let sink = received.clone();
        cx.update(|cx| {
            cx.subscribe(view, move |_, event: &StartupEvent, _| match event {
                StartupEvent::Loaded(loaded) => sink.borrow_mut().push(loaded.clone()),
            })
            .detach();
        });
        received
    }

    fn saved(path: &str) -> SavedRepository {
        SavedRepository {
            path: PathBuf::from(path),
            remote_url: "git@bitbucket.org:team/a.git".into(),
            project_id: "p1".into(),
            identifier: "A".into(),
            adrs: Vec::new(),
            guardrails: None,
        }
    }

    #[gpui::test]
    fn view_should_emit_the_saved_list_for_the_email_once(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        saved_repositories::save(folder.path(), "sam@foxsense.io", &[saved("/r/a")]).unwrap();
        let directory = Some(folder.path().to_path_buf());
        let view = cx.new(|cx| StartupView::new(directory, "sam@foxsense.io".into(), cx));
        let received = record_loaded(&view, cx);

        cx.run_until_parked();

        let received = received.borrow();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].repositories, vec![saved("/r/a")]);
        assert_eq!(received[0].warning, None);
    }

    #[gpui::test]
    fn view_should_not_read_another_users_list(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        saved_repositories::save(folder.path(), "other@foxsense.io", &[saved("/r/a")]).unwrap();
        let directory = Some(folder.path().to_path_buf());
        let view = cx.new(|cx| StartupView::new(directory, "sam@foxsense.io".into(), cx));
        let received = record_loaded(&view, cx);

        cx.run_until_parked();

        assert_eq!(received.borrow().as_slice(), &[Loaded::default()]);
    }

    #[gpui::test]
    fn view_should_pass_on_the_warning_for_a_damaged_file(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        saved_repositories::save(folder.path(), "sam@foxsense.io", &[]).unwrap();
        for entry in fs::read_dir(folder.path()).unwrap() {
            fs::write(entry.unwrap().path(), "damaged{").unwrap();
        }
        let directory = Some(folder.path().to_path_buf());
        let view = cx.new(|cx| StartupView::new(directory, "sam@foxsense.io".into(), cx));
        let received = record_loaded(&view, cx);

        cx.run_until_parked();

        let received = received.borrow();
        assert!(received[0].repositories.is_empty());
        assert!(received[0].warning.is_some());
    }

    #[gpui::test]
    fn view_without_a_data_folder_should_emit_an_empty_list(cx: &mut TestAppContext) {
        let view = cx.new(|cx| StartupView::new(None, "sam@foxsense.io".into(), cx));
        let received = record_loaded(&view, cx);

        cx.run_until_parked();

        assert_eq!(received.borrow().as_slice(), &[Loaded::default()]);
    }

    #[gpui::test]
    fn dropping_the_view_before_the_load_ends_should_emit_nothing(cx: &mut TestAppContext) {
        let view = cx.new(|cx| StartupView::new(None, "sam@foxsense.io".into(), cx));
        let received = record_loaded(&view, cx);
        drop(view);
        cx.update(|_| {});

        cx.run_until_parked();

        assert!(received.borrow().is_empty());
    }
}
