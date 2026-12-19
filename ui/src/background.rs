//! Running blocking work off the UI thread.
//!
//! The core crates block (disk, HTTP, keychain over D-Bus, git), so they
//! never run on gpui's executors. Short work (loading a list, saving
//! settings) runs on a thread of its own through [`run`]; long work with
//! progress goes through `ferrite_app::jobs` and the jobs model.

use std::future::Future;

/// Run `work` on a new thread and resolve to its result. A panic in
/// `work` resolves to `Err` with the panic message.
pub fn run<T, F>(work: F) -> impl Future<Output = Result<T, String>> + use<T, F>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("ferrite-ui-io".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .map_err(|p| panic_text(&*p));
            let _ = tx.send_blocking(result);
        })
        .map_err(|e| format!("could not start a thread: {e}"));
    async move {
        spawned?;
        rx.recv()
            .await
            .map_err(|_| "the worker thread ended without a result".to_owned())?
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a worker thread panicked".to_owned())
}
