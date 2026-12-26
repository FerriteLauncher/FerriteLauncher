//! Bringing the window to the front.
//!
//! A Wayland desktop only lets a window come to the front with a token that
//! it gave out for something the user did: started Ferrite again, or
//! clicked its icon in the tray. gpui 0.3 takes such a token once, when it
//! starts, and has no way to give it another one, so the request goes to
//! the compositor from here, over gpui's own connection.

use gpui::Window;

/// Bring `window` to the front. `token` is what the desktop gave for it.
pub fn raise(window: &Window, token: Option<&str>) {
    #[cfg(target_os = "linux")]
    if let Some(token) = token {
        match wayland::activate(window, token) {
            Ok(()) => return,
            Err(e) => eprintln!("warning: could not bring the window to the front: {e}"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = token;
    window.activate_window();
}

/// The token this start got from the desktop, for a copy that runs already.
/// It stays in place: gpui takes it when this copy opens a window itself.
pub fn token_of_this_start() -> Option<String> {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok()?;
    (!token.is_empty()).then_some(token)
}

#[cfg(target_os = "linux")]
mod wayland {
    use gpui::Window;
    use raw_window_handle::{
        HasDisplayHandle as _, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
    };
    use wayland_backend::client::{Backend, ObjectId};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_registry::WlRegistry, wl_surface::WlSurface};
    use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle, delegate_noop};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    struct Nothing;

    impl Dispatch<WlRegistry, GlobalListContents> for Nothing {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: <WlRegistry as wayland_client::Proxy>::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    delegate_noop!(Nothing: ignore XdgActivationV1);

    pub fn activate(window: &Window, token: &str) -> anyhow::Result<()> {
        let RawDisplayHandle::Wayland(display) = window.display_handle()?.as_raw() else {
            anyhow::bail!("not a Wayland display");
        };
        // `Window` has another method of this name.
        let handle = HasWindowHandle::window_handle(window)?;
        let RawWindowHandle::Wayland(surface) = handle.as_raw() else {
            anyhow::bail!("not a Wayland window");
        };
        // SAFETY: gpui's connection, which lives as long as `window`.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        // SAFETY: the surface of `window`, on the same connection.
        let id =
            unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast())? };
        let surface = WlSurface::from_id(&connection, id)?;
        let (globals, queue) = registry_queue_init::<Nothing>(&connection)?;
        let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ())?;
        activation.activate(token.to_owned(), &surface);
        activation.destroy();
        connection.flush()?;
        Ok(())
    }
}
