// ADR: Sam-ADR-003
//! Full-window startup screen shown after sign-in. It shows the real progress
//! of the Repository scan and hands over to the Main window as soon as the
//! First batch is found, without waiting for the scan to end.

use gpui::{
    Context, Entity, EventEmitter, FontWeight, IntoElement, Render, Subscription, Window, div,
    prelude::*, px,
};

use crate::{
    features::repo_scan::{RepositoryScan, ScanState},
    theme,
};

pub enum StartupEvent {
    /// The Main window can open.
    Ready,
}

pub struct StartupView {
    scan: Entity<RepositoryScan>,
    announced: bool,
    _observation: Subscription,
}

impl EventEmitter<StartupEvent> for StartupView {}

impl StartupView {
    pub fn new(scan: Entity<RepositoryScan>, cx: &mut Context<Self>) -> Self {
        let observation = cx.observe(&scan, |this, _, cx| {
            if !this.announced && this.scan.read(cx).is_ready() {
                this.announced = true;
                cx.emit(StartupEvent::Ready);
            }
            cx.notify();
        });
        Self {
            scan,
            announced: false,
            _observation: observation,
        }
    }
}

impl Render for StartupView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = self.scan.read(cx);
        let (marker, color) = match scan.state() {
            ScanState::Running => ("●", theme::accent()),
            ScanState::Done => ("✓", theme::success()),
            ScanState::Failed(_) => ("!", theme::danger()),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .gap_6()
            .bg(theme::bg())
            .text_color(theme::text())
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
                    .child(div().w(px(16.0)).text_color(color).child(marker))
                    .child(scan.label()),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs, path::PathBuf, rc::Rc};

    use adrhub_git::Repository;
    use gpui::{Entity, TestAppContext};
    use tempfile::TempDir;

    use super::*;
    use crate::features::repo_scan::{FIRST_BATCH, RepositoryScan, ScanMessage};

    fn repository(name: &str) -> Repository {
        Repository {
            path: PathBuf::from(format!("/r/{name}")),
            remote_urls: vec!["u".into()],
        }
    }

    fn count_ready(view: &Entity<StartupView>, cx: &mut TestAppContext) -> Rc<Cell<usize>> {
        let ready = Rc::new(Cell::new(0));
        let counter = ready.clone();
        cx.update(|cx| {
            cx.subscribe(view, move |_, _: &StartupEvent, _| {
                counter.set(counter.get() + 1)
            })
            .detach();
        });
        ready
    }

    #[gpui::test]
    fn view_should_emit_ready_once_when_the_first_batch_is_found(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let path = folder.path().to_path_buf();
        let scan = cx.new(|cx| RepositoryScan::new(Some(path), cx));
        let view = cx.new(|cx| StartupView::new(scan.clone(), cx));
        let ready = count_ready(&view, cx);

        scan.update(cx, |scan, cx| {
            for index in 0..FIRST_BATCH + 3 {
                scan.apply(ScanMessage::Found(repository(&index.to_string())), cx);
            }
        });

        assert_eq!(ready.get(), 1);
    }

    #[gpui::test]
    fn view_should_not_emit_ready_before_the_first_batch(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let path = folder.path().to_path_buf();
        let scan = cx.new(|cx| RepositoryScan::new(Some(path), cx));
        let view = cx.new(|cx| StartupView::new(scan.clone(), cx));
        let ready = count_ready(&view, cx);

        scan.update(cx, |scan, cx| {
            scan.apply(ScanMessage::Found(repository("a")), cx)
        });

        assert_eq!(ready.get(), 0);
    }

    #[gpui::test]
    fn view_should_emit_ready_when_a_small_scan_finishes(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let repo = folder.path().join("a");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/config"), "[remote \"o\"]\n\turl = u1\n").unwrap();
        let path = folder.path().to_path_buf();
        let scan = cx.new(|cx| RepositoryScan::new(Some(path), cx));
        let view = cx.new(|cx| StartupView::new(scan.clone(), cx));
        let ready = count_ready(&view, cx);

        cx.run_until_parked();

        assert_eq!(ready.get(), 1);
    }

    #[gpui::test]
    fn view_should_emit_ready_when_the_scan_fails(cx: &mut TestAppContext) {
        let scan = cx.new(|cx| RepositoryScan::new(None, cx));
        let view = cx.new(|cx| StartupView::new(scan.clone(), cx));
        let ready = count_ready(&view, cx);

        cx.run_until_parked();

        assert_eq!(ready.get(), 1);
    }
}
