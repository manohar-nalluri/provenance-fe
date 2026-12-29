use std::{
    cell::{Cell, RefCell},
    sync::Mutex,
};

use gpui::{Modifiers, TestAppContext, VisualTestContext};

use super::*;

const CLAUDE: AgentChoice = AgentChoice { agent: AgentKind::ClaudeCode, connection: Connection::Headless };

struct World {
    dialog: Entity<SettingsDialog>,
    saved: Rc<RefCell<Vec<AgentChoice>>>,
    disk_full: Rc<Cell<bool>>,
    /// Why Antigravity cannot be used, if it cannot.
    antigravity: Arc<Mutex<Option<&'static str>>>,
    closed: Rc<Cell<usize>>,
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    antigravity: Option<&'static str>,
) -> (World, &'a mut VisualTestContext) {
    let antigravity = Arc::new(Mutex::new(antigravity));
    let (saved, disk_full, closed) = (Rc::<RefCell<Vec<_>>>::default(), Rc::<Cell<bool>>::default(), Rc::<Cell<usize>>::default());
    let state = antigravity.clone();
    let check: Check = Arc::new(move |agent| match (agent, *state.lock().unwrap()) {
        (AgentKind::Antigravity, Some(why)) => Err(why.to_owned()),
        _ => Ok("1.2.3".to_owned()),
    });
    let (to, full) = (saved.clone(), disk_full.clone());
    let choose: Choose = Rc::new(move |choice, _| {
        if full.get() {
            return Err("the disk is full".to_owned());
        }
        to.borrow_mut().push(choice);
        Ok(())
    });
    let (dialog, cx) = cx.add_window_view(|_, cx| SettingsDialog::new(CLAUDE, check, choose, cx));
    let count = closed.clone();
    cx.update(|_, cx| cx.subscribe(&dialog, move |_, _: &Close, _| count.set(count.get() + 1)).detach());
    cx.run_until_parked();
    (World { dialog, saved, disk_full, antigravity, closed }, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} is not shown"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn picking_an_agent_saves_it_at_once_and_hides_claudes_own_switch(cx: &mut TestAppContext) {
    let (world, cx) = open(cx, None);
    assert!(cx.debug_bounds("settings-acp").is_some());
    click(cx, "settings-antigravity");
    let expected = AgentChoice { agent: AgentKind::Antigravity, ..CLAUDE };
    assert_eq!(*world.saved.borrow(), [expected]);
    assert_eq!(world.dialog.read_with(cx, |d, _| d.choice()), expected);
    assert!(cx.debug_bounds("settings-acp").is_none());
    click(cx, "settings-antigravity");
    assert_eq!(world.saved.borrow().len(), 1, "nothing changed");
}

#[gpui::test]
fn an_agent_that_cannot_be_used_cannot_be_picked_until_it_is_ready(cx: &mut TestAppContext) {
    let (world, cx) = open(cx, Some("not signed in"));
    let readiness = world.dialog.read_with(cx, |d, _| d.readiness(AgentKind::Antigravity).clone());
    assert_eq!(readiness, Readiness::NotReady("not signed in".into()));
    click(cx, "settings-antigravity");
    assert!(world.saved.borrow().is_empty());

    *world.antigravity.lock().unwrap() = None;
    click(cx, "settings-check-again");
    assert!(cx.debug_bounds("settings-check-again").is_none());
    click(cx, "settings-antigravity");
    assert_eq!(world.saved.borrow().len(), 1);
}

#[gpui::test]
fn the_acp_switch_turns_on_and_off(cx: &mut TestAppContext) {
    let (world, cx) = open(cx, None);
    click(cx, "settings-acp");
    click(cx, "settings-acp");
    assert_eq!(*world.saved.borrow(), [AgentChoice { connection: Connection::Acp, ..CLAUDE }, CLAUDE]);
}

#[gpui::test]
fn a_choice_that_cannot_be_saved_is_not_made(cx: &mut TestAppContext) {
    let (world, cx) = open(cx, None);
    world.disk_full.set(true);
    click(cx, "settings-antigravity");
    assert_eq!(world.dialog.read_with(cx, |d, _| d.choice()), CLAUDE);
    assert!(world.dialog.read_with(cx, |d, _| d.error().unwrap().contains("the disk is full")));
    assert!(cx.debug_bounds("settings-error").is_some());
}

#[gpui::test]
fn done_and_escape_close_it(cx: &mut TestAppContext) {
    let (world, cx) = open(cx, None);
    click(cx, "settings-done");
    cx.simulate_keystrokes("escape");
    assert_eq!(world.closed.get(), 2);
}
