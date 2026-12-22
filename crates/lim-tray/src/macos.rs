use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
use objc2_foundation::{NSObject, NSString};

use crate::{Event, OnEvent, Status};

const SHOW: isize = -1;
const QUIT: isize = -2;

struct Ivars {
    on_event: OnEvent,
    /// Node ids, indexed by the tag of their menu item.
    ids: std::cell::RefCell<Vec<String>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Drop is not implemented.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LimTrayTarget"]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        #[unsafe(method(clicked:))]
        fn clicked(&self, item: &NSMenuItem) {
            let event = match item.tag() {
                SHOW => Event::Show,
                QUIT => Event::Quit,
                n => match self.ivars().ids.borrow().get(n as usize) {
                    Some(id) => Event::Open(id.clone()),
                    None => return,
                },
            };
            (self.ivars().on_event)(event);
        }
    }
);

pub struct Tray {
    item: Retained<NSStatusItem>,
    target: Retained<Target>,
    mtm: MainThreadMarker,
}

impl Tray {
    pub fn new(on_event: OnEvent) -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("the menu bar needs the main thread")?;
        let target = Target::alloc(mtm).set_ivars(Ivars {
            on_event,
            ids: Default::default(),
        });
        // SAFETY: NSObject's init has this signature.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        // -1 is NSVariableStatusItemLength.
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.);
        let mut tray = Self { item, target, mtm };
        tray.set(&Status::default());
        Ok(tray)
    }

    pub fn set(&mut self, status: &Status) {
        let mtm = self.mtm;
        if let Some(button) = self.item.button(mtm) {
            button.setTitle(&NSString::from_str(&status.title()));
        }
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let add = |title: &str, tag: Option<isize>| {
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(title));
            match tag {
                Some(tag) => {
                    item.setTag(tag);
                    let target: &AnyObject = &self.target;
                    // SAFETY: `clicked:` takes the sending menu item, and the
                    // target outlives the menu: the tray holds both.
                    unsafe {
                        item.setTarget(Some(target));
                        item.setAction(Some(sel!(clicked:)));
                    }
                }
                None => item.setEnabled(false),
            }
            menu.addItem(&item);
        };
        add(&status.summary(), None);
        let mut ids = Vec::new();
        for (n, entry) in status.agents.iter().enumerate() {
            add(&Status::label(entry), Some(n as isize));
            ids.push(entry.id.clone());
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("Show Lim", Some(SHOW));
        add("Quit Lim", Some(QUIT));
        *self.target.ivars().ids.borrow_mut() = ids;
        self.item.setMenu(Some(&menu));
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
