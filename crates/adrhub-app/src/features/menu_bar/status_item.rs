//! The macOS menu bar item itself (AppKit's NSStatusItem; gpui has none). Clicks are passed to
//! the app as [`MenuAction`]s through a channel the app drains on its own thread.

use std::sync::mpsc::Sender;

use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, sel,
};
use objc2_app_kit::{
    NSCellImagePosition, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSObjectProtocol, NSSize, NSString};

use super::{
    LOGIN_LABEL, MenuModel, OPEN_LABEL, QUIT_LABEL, START_LABEL, STOP_LABEL, Toggle,
};

/// The logo, 36 px for an 18 pt menu bar icon on Retina screens.
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/brand/menu-bar-logo.png");
const LOGO_POINTS: f64 = 18.0;

/// The logo as an image for the menu bar button; `None` if AppKit cannot read it.
fn logo() -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(LOGO_PNG);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    image.setSize(NSSize::new(LOGO_POINTS, LOGO_POINTS));
    Some(image)
}

/// What the User clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Open,
    Toggle,
    StartAtLogin,
    Quit,
}

const OPEN_TAG: isize = 1;
const TOGGLE_TAG: isize = 2;
const LOGIN_TAG: isize = 3;
const QUIT_TAG: isize = 4;

struct TargetIvars {
    actions: Sender<MenuAction>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the class adds one action method.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ProvenanceMenuTarget"]
    #[ivars = TargetIvars]
    struct MenuTarget;

    unsafe impl NSObjectProtocol for MenuTarget {}

    impl MenuTarget {
        #[unsafe(method(menuItemClicked:))]
        fn menu_item_clicked(&self, item: &NSMenuItem) {
            let action = match item.tag() {
                OPEN_TAG => MenuAction::Open,
                TOGGLE_TAG => MenuAction::Toggle,
                LOGIN_TAG => MenuAction::StartAtLogin,
                QUIT_TAG => MenuAction::Quit,
                _ => return,
            };
            let _ = self.ivars().actions.send(action);
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker, actions: Sender<MenuAction>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { actions });
        // SAFETY: NSObject's `init` on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }
}

/// The item in the menu bar, kept alive while the app runs.
pub struct StatusItem {
    item: Retained<NSStatusItem>,
    target: Retained<MenuTarget>,
    mtm: MainThreadMarker,
}

impl StatusItem {
    /// Adds the item to the menu bar. `None` off the main thread.
    pub fn new(actions: Sender<MenuAction>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let item =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let target = MenuTarget::new(mtm, actions);
        Some(Self { item, target, mtm })
    }

    /// Shows `model`: the title and a freshly built menu.
    pub fn show(&self, model: &MenuModel) {
        if let Some(button) = self.item.button(self.mtm) {
            if button.image().is_none()
                && let Some(logo) = logo()
            {
                button.setImage(Some(&logo));
                button.setImagePosition(NSCellImagePosition::ImageOnly);
            }
            button.setTitle(&NSString::from_str(model.title));
        }
        let menu = NSMenu::new(self.mtm);
        // Status lines are information, not actions.
        for line in [&model.server_line, &model.local_db_line] {
            let entry = self.entry(line, None);
            entry.setEnabled(false);
            menu.addItem(&entry);
        }
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        let toggle = match model.toggle {
            Toggle::Start => START_LABEL,
            Toggle::Stop => STOP_LABEL,
        };
        menu.addItem(&self.entry(toggle, Some(TOGGLE_TAG)));
        menu.addItem(&self.entry(OPEN_LABEL, Some(OPEN_TAG)));
        let login = self.entry(LOGIN_LABEL, Some(LOGIN_TAG));
        login.setState(isize::from(model.start_at_login));
        menu.addItem(&login);
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        menu.addItem(&self.entry(QUIT_LABEL, Some(QUIT_TAG)));
        self.item.setMenu(Some(&menu));
    }

    fn entry(&self, title: &str, tag: Option<isize>) -> Retained<NSMenuItem> {
        let entry = NSMenuItem::new(self.mtm);
        entry.setTitle(&NSString::from_str(title));
        if let Some(tag) = tag {
            entry.setTag(tag);
            // SAFETY: the target outlives the menu (both live as long as `self`), and it
            // implements `menuItemClicked:`.
            unsafe {
                entry.setTarget(Some(&self.target));
                entry.setAction(Some(sel!(menuItemClicked:)));
            }
        }
        entry
    }
}
