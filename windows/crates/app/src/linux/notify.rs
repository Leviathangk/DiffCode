//! The notifications of terminals nobody looks at (#134, #190), through the desktop's notification service
//! (`org.freedesktop.Notifications` on the session bus). Without a bus or a service nothing shows and nothing is said.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use diffcode_ui::platform::Note;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// The notes showing, by the service's number for each.
type Sent = Rc<RefCell<HashMap<u32, Note>>>;
/// A note was clicked; the token lets the window come forward where the desktop asks for one.
type Clicked = Rc<dyn Fn(Note, Option<String>)>;

pub struct Notes {
    bus: Rc<RefCell<Option<gio::DBusConnection>>>,
    sent: Sent,
    clicked: Clicked,
}

impl Notes {
    pub fn new(clicked: impl Fn(Note, Option<String>) + 'static) -> Notes {
        Notes { bus: Rc::default(), sent: Rc::default(), clicked: Rc::new(clicked) }
    }

    /// Shows `note`, unless a window of DiffCode's own (a file dialog too) came to the front meanwhile.
    pub fn show(&self, note: &Note) {
        let in_front = gtk::Window::list_toplevels().iter().filter_map(|w| w.downcast_ref::<gtk::Window>()).any(|w| w.is_active());
        if in_front && !note.in_front {
            return;
        }
        if let Some(bus) = self.bus.borrow().as_ref() {
            return send(bus, note.clone(), self.sent.clone());
        }
        // The first one: the bus is asked for only now.
        let (note, kept, sent, clicked) = (note.clone(), self.bus.clone(), self.sent.clone(), self.clicked.clone());
        gio::bus_get(gio::BusType::Session, None::<&gio::Cancellable>, move |bus| {
            let Ok(bus) = bus else { return };
            if kept.borrow().is_none() {
                listen(&bus, sent.clone(), clicked);
                *kept.borrow_mut() = Some(bus.clone());
            }
            send(&bus, note, sent);
        });
    }

    /// The user is back: what the notes told is there to see.
    pub fn clear(&self) {
        let ids: Vec<u32> = self.sent.borrow_mut().drain().map(|(id, _)| id).collect();
        if let Some(bus) = self.bus.borrow().as_ref() {
            for id in ids {
                call(bus, "CloseNotification", &(id,).to_variant(), |_| {});
            }
        }
    }
}

fn call(bus: &gio::DBusConnection, method: &str, parameters: &glib::Variant, answered: impl FnOnce(glib::Variant) + 'static) {
    let none = None::<&gio::Cancellable>;
    bus.call(Some(SERVICE), PATH, SERVICE, method, Some(parameters), None, gio::DBusCallFlags::NONE, 5000, none, move |answer| {
        if let Ok(answer) = answer {
            answered(answer);
        }
    });
}

fn send(bus: &gio::DBusConnection, note: Note, sent: Sent) {
    let hints: HashMap<String, glib::Variant> = HashMap::from([("urgency".to_string(), 1u8.to_variant())]);
    let actions = vec!["default".to_string(), diffcode_ui::core::lang::l("Show", "查看")];
    // The body may hold markup, so what looks like it is escaped; the title may not.
    let body = glib::markup_escape_text(&note.body).to_string();
    let parameters = ("DiffCode", 0u32, "DiffCode", note.title.as_str(), body.as_str(), actions, hints, -1i32).to_variant();
    call(bus, "Notify", &parameters, move |answer| {
        if let Some(id) = answer.try_child_value(0).and_then(|v| v.get::<u32>()) {
            sent.borrow_mut().insert(id, note);
        }
    });
}

/// Hears of clicks, and of notes that went.
fn listen(bus: &gio::DBusConnection, sent: Sent, clicked: Clicked) {
    let token: RefCell<Option<(u32, String)>> = RefCell::new(None);
    let heard = move |_: &gio::DBusConnection, _: &str, _: &str, _: &str, signal: &str, parameters: &glib::Variant| {
        let Some(id) = parameters.try_child_value(0).and_then(|v| v.get::<u32>()) else { return };
        match signal {
            // Comes just before the click it is for.
            "ActivationToken" => {
                let text = parameters.try_child_value(1).and_then(|v| v.get::<String>());
                *token.borrow_mut() = text.map(|text| (id, text));
            }
            "ActionInvoked" => {
                let note = sent.borrow_mut().remove(&id);
                let token = token.borrow_mut().take().filter(|(of, _)| *of == id).map(|(_, text)| text);
                if let Some(note) = note {
                    clicked(note, token);
                }
            }
            "NotificationClosed" => {
                sent.borrow_mut().remove(&id);
            }
            _ => {}
        }
    };
    bus.signal_subscribe(Some(SERVICE), Some(SERVICE), None, Some(PATH), None, gio::DBusSignalFlags::NONE, heard);
}
