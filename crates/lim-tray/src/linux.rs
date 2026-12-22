use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::StandardItem;
use ksni::{Category, MenuItem};

use crate::{Event, OnEvent, Status};

struct Item {
    status: Status,
    on_event: OnEvent,
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "lim".into()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn title(&self) -> String {
        self.status.title()
    }

    fn icon_name(&self) -> String {
        if self.status.waiting > 0 {
            "dialog-warning".into()
        } else {
            "utilities-terminal".into()
        }
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.status.title(),
            description: self.status.summary(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.on_event)(Event::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: String, event: Event| -> MenuItem<Self> {
            StandardItem {
                label,
                activate: Box::new(move |this: &mut Self| (this.on_event)(event.clone())),
                ..Default::default()
            }
            .into()
        };
        let mut menu: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: self.status.summary(),
                enabled: false,
                ..Default::default()
            }
            .into(),
        ];
        for entry in &self.status.agents {
            // A single underscore would be read as a mnemonic.
            let label = Status::label(entry).replace('_', "__");
            menu.push(item(label, Event::Open(entry.id.clone())));
        }
        menu.push(MenuItem::Separator);
        menu.push(item("Show Lim".into(), Event::Show));
        menu.push(item("Quit Lim".into(), Event::Quit));
        menu
    }
}

pub struct Tray {
    handle: Handle<Item>,
}

impl Tray {
    pub fn new(on_event: OnEvent) -> Result<Self, String> {
        let item = Item {
            status: Status::default(),
            on_event,
        };
        let handle = item.spawn().map_err(|e| {
            format!("no StatusNotifierItem host ({e}); stock GNOME needs an extension")
        })?;
        Ok(Self { handle })
    }

    pub fn set(&mut self, status: &Status) {
        let status = status.clone();
        self.handle.update(move |item| item.status = status);
    }
}
