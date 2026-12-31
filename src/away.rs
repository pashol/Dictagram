//! Says when the screen locks or the PC is about to sleep, as D-Bus tells it.
use zbus::blocking::{Connection, MessageIterator};
use zbus::{MatchRule, message::Type};

use crate::{Ev, post};

/// Whether a signal means you are leaving: its name, and its yes-or-no argument if it has one.
fn leaving(member: &str, on: Option<bool>) -> bool {
    match member {
        // the lockers: org.freedesktop, org.gnome and org.xfce .ScreenSaver
        "ActiveChanged" | "PrepareForSleep" => on == Some(true),
        // logind asks the session to lock
        "Lock" => true,
        _ => false,
    }
}

/// Listens on both buses; a desktop without them simply never says anything.
pub fn watch() {
    let savers = ["org.freedesktop.ScreenSaver", "org.gnome.ScreenSaver", "org.xfce.ScreenSaver"];
    for interface in savers {
        follow(Connection::session, interface, "ActiveChanged");
    }
    follow(Connection::system, "org.freedesktop.login1.Manager", "PrepareForSleep");
    follow(Connection::system, "org.freedesktop.login1.Session", "Lock");
}

fn follow(bus: fn() -> zbus::Result<Connection>, interface: &'static str, member: &'static str) {
    std::thread::spawn(move || -> zbus::Result<()> {
        let rule = MatchRule::builder().msg_type(Type::Signal).interface(interface)?.member(member)?.build();
        for message in MessageIterator::for_match_rule(rule, &bus()?, None)? {
            if leaving(member, message?.body().deserialize::<bool>().ok()) {
                post(Ev::Away);
            }
        }
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn locking_and_sleeping_count_unlocking_does_not() {
        use super::leaving;
        assert!(leaving("ActiveChanged", Some(true)) && leaving("PrepareForSleep", Some(true)) && leaving("Lock", None));
        assert!(!leaving("ActiveChanged", Some(false)) && !leaving("PrepareForSleep", Some(false)) && !leaving("Unlock", None));
    }

    /// Against a private bus: dbus-run-session cargo test --bin dictagram -- --ignored bus
    #[test]
    #[ignore]
    fn a_locker_on_the_bus_is_heard() {
        let (tx, rx) = std::sync::mpsc::channel();
        crate::EVENTS.set(tx).unwrap();
        super::watch();
        let wait = std::time::Duration::from_secs(1);
        std::thread::sleep(wait);
        let emit = |interface: &str, on: &str| {
            let signal = format!("{interface}.ActiveChanged");
            let sent = std::process::Command::new("gdbus").args(["emit", "--session", "--object-path", "/ScreenSaver", "--signal", &signal, on]).status();
            assert!(sent.unwrap().success());
        };
        emit("org.freedesktop.ScreenSaver", "false");
        assert!(rx.recv_timeout(wait).is_err(), "unlocking is not leaving");
        for interface in ["org.freedesktop.ScreenSaver", "org.xfce.ScreenSaver"] {
            emit(interface, "true");
            assert!(matches!(rx.recv_timeout(wait), Ok(crate::Ev::Away)), "{interface}");
        }
    }
}
