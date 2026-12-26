//! Ferrite's icon in the system tray: the notification area of Windows,
//! the menu bar of macOS, and on Linux whatever shows
//! `StatusNotifierItem`s (KDE Plasma, most panels, and GNOME with an
//! extension). It is there only while Ferrite goes on without its window.
//!
//! Nothing here knows about windows or jobs: what the user does with the
//! icon goes out through a channel.

use async_channel::Sender;

use crate::strings as s;

/// What the user did with the icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Clicked it, or chose to open the window in its menu. The token is
    /// what the desktop gave for that, if anything.
    Open(Option<String>),
    /// Chose to quit in its menu.
    Quit(Option<String>),
}

const ICONS: [&[u8]; 5] = [
    include_bytes!("../../assets/icons/png/ferrite-16.png"),
    include_bytes!("../../assets/icons/png/ferrite-24.png"),
    include_bytes!("../../assets/icons/png/ferrite-32.png"),
    include_bytes!("../../assets/icons/png/ferrite-48.png"),
    include_bytes!("../../assets/icons/png/ferrite-64.png"),
];

fn decode(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory(png)
        .expect("the icons are PNG files")
        .into_rgba8()
}

#[cfg(not(test))]
pub use platform::{Shown, available, remove, show};
#[cfg(test)]
pub use pretend::{Shown, available, remove, show};

/// Tests have no desktop.
#[cfg(test)]
mod pretend {
    use super::*;

    pub struct Shown;

    pub async fn show(_: Sender<Event>) -> Result<Shown, String> {
        Ok(Shown)
    }

    pub fn remove() {}

    pub async fn available() -> bool {
        true
    }
}

#[cfg(target_os = "linux")]
#[cfg_attr(test, allow(dead_code))]
mod platform {
    use std::time::Duration;

    use ksni::blocking::{Handle, TrayMethods as _};
    use ksni::menu::StandardItem;

    use super::*;
    use crate::background;

    struct Icon {
        events: Sender<Event>,
        pictures: Vec<ksni::Icon>,
    }

    impl Icon {
        fn send(&self, event: fn(Option<String>) -> Event) {
            let token = ksni::current_xdg_activation_token().or_else(|| {
                // Plasma may send it just after the click.
                std::thread::sleep(Duration::from_millis(5));
                ksni::current_xdg_activation_token()
            });
            let _ = self.events.send_blocking(event(token));
        }
    }

    impl ksni::Tray for Icon {
        fn id(&self) -> String {
            "ferrite".into()
        }

        fn title(&self) -> String {
            s::APP_NAME.into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.pictures.clone()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: s::APP_NAME.into(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.send(Event::Open);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let item = |label: &str, event: fn(Option<String>) -> Event| {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |icon: &mut Self| icon.send(event)),
                    ..Default::default()
                }
                .into()
            };
            vec![
                item(s::TRAY_OPEN, Event::Open),
                item(s::TRAY_QUIT, Event::Quit),
            ]
        }
    }

    /// The icon shows until this is dropped.
    pub struct Shown(Handle<Icon>);

    impl Drop for Shown {
        fn drop(&mut self) {
            // Nothing waits for it to be gone.
            self.0.shutdown();
        }
    }

    /// Show the icon, or say why it cannot be seen on this desktop.
    pub async fn show(events: Sender<Event>) -> Result<Shown, String> {
        let shown = background::run(move || {
            let pictures = ICONS
                .iter()
                .map(|png| {
                    let mut picture = decode(png);
                    for pixel in picture.pixels_mut() {
                        pixel.0.rotate_right(1); // RGBA to ARGB
                    }
                    ksni::Icon {
                        width: picture.width() as i32,
                        height: picture.height() as i32,
                        data: picture.into_raw(),
                    }
                })
                .collect();
            Icon { events, pictures }.spawn()
        });
        shown.await?.map(Shown).map_err(|e| e.to_string())
    }

    /// Take the icon away for good, before the program ends.
    pub fn remove() {}

    /// Whether this desktop shows tray icons now.
    pub async fn available() -> bool {
        let asked = background::run(|| -> zbus::Result<bool> {
            let bus = zbus::blocking::connection::Builder::session()?
                .method_timeout(Duration::from_secs(2))
                .build()?;
            let name = "org.kde.StatusNotifierWatcher";
            zbus::blocking::Proxy::new(&bus, name, "/StatusNotifierWatcher", name)?
                .get_property("IsStatusNotifierHostRegistered")
        });
        matches!(asked.await, Ok(Ok(true)))
    }
}

#[cfg(not(target_os = "linux"))]
#[cfg_attr(test, allow(dead_code))]
mod platform {
    use std::cell::RefCell;
    use std::sync::Arc;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::*;

    thread_local! {
        /// Made once and then only hidden: Windows remembers for each icon
        /// of a program whether the user wants to see it always.
        static ICON: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    }

    /// The icon shows until this is dropped.
    pub struct Shown(());

    impl Drop for Shown {
        fn drop(&mut self) {
            ICON.with_borrow(|icon| {
                if let Some(icon) = icon {
                    let _ = icon.set_visible(false);
                }
            });
        }
    }

    /// Show the icon. Must be called on the main thread.
    pub async fn show(events: Sender<Event>) -> Result<Shown, String> {
        ICON.with_borrow_mut(|icon| {
            if icon.is_none() {
                *icon = Some(make(events)?);
            }
            let visible = icon.as_ref().map(|i| i.set_visible(true));
            visible.transpose().map_err(|e| e.to_string())?;
            Ok(Shown(()))
        })
    }

    /// Take the icon away for good, before the program ends: Windows would
    /// go on showing it until the pointer is over it.
    pub fn remove() {
        drop(ICON.take());
    }

    pub async fn available() -> bool {
        true
    }

    fn make(events: Sender<Event>) -> Result<TrayIcon, String> {
        let open = MenuItem::new(s::TRAY_OPEN, true, None);
        let quit = MenuItem::new(s::TRAY_QUIT, true, None);
        let menu = Menu::with_items(&[&open, &quit]).map_err(|e| e.to_string())?;
        let (open, quit) = (open.id().clone(), quit.id().clone());
        let from_menu = events.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if e.id == open {
                let _ = from_menu.send_blocking(Event::Open(None));
            } else if e.id == quit {
                let _ = from_menu.send_blocking(Event::Quit(None));
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |e| {
            // On macOS a click opens the menu, as the menu bar does.
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
                && cfg!(windows)
            {
                let _ = events.send_blocking(Event::Open(None));
            }
        }));
        let picture = decode(ICONS[best_size()]);
        let (width, height) = picture.dimensions();
        let picture =
            Icon::from_rgba(picture.into_raw(), width, height).map_err(|e| e.to_string())?;
        TrayIconBuilder::new()
            .with_tooltip(s::APP_NAME)
            .with_icon(picture)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build()
            .map_err(|e| e.to_string())
    }

    /// Which of [`ICONS`] needs the least scaling.
    fn best_size() -> usize {
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
            // SAFETY: takes no pointers.
            let wanted = unsafe { GetSystemMetrics(SM_CXSMICON) };
            [16, 24, 32, 48]
                .iter()
                .position(|size| *size >= wanted)
                .unwrap_or(ICONS.len() - 1)
        }
        #[cfg(not(windows))]
        {
            // The menu bar is 18 points high, with 2 pixels for each.
            3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_have_the_sizes_that_are_chosen_from() {
        let sizes = ICONS.map(|png| decode(png).dimensions());
        assert_eq!(sizes, [16, 24, 32, 48, 64].map(|n| (n, n)));
    }
}
