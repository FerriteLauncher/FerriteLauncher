//! Long-running work on threads of its own.
//!
//! The core crates block (HTTP, the keychain, git, the game process), so a
//! front end never runs them on its UI or async executor. A job runs one
//! closure on a new OS thread; the closure reports events through a
//! channel that the front end drains (the UI with `recv().await`, the CLI
//! with `recv_blocking`), and it can be cancelled through its
//! [`CancelToken`].

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

pub use async_channel::{Receiver, Sender, TryRecvError};
pub use ferrite_net::download::CancelToken;

/// Identifies a job for the lifetime of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

impl JobId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        JobId(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What the closure of a job gets: a way to report, and its cancel token.
pub struct JobContext<E> {
    pub id: JobId,
    pub cancel: CancelToken,
    events: Sender<E>,
}

impl<E> Clone for JobContext<E> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            cancel: self.cancel.clone(),
            events: self.events.clone(),
        }
    }
}

impl<E: Send> JobContext<E> {
    /// Report an event. Events sent after nobody listens any more are
    /// dropped: a job keeps running when its view is closed.
    pub fn emit(&self, event: E) {
        let _ = self.events.send_blocking(event);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// A started job: its id, its cancel token, the receiving end of its
/// events, and its thread (which returns the job's result).
pub struct JobHandle<E, T> {
    pub id: JobId,
    pub cancel: CancelToken,
    pub events: Receiver<E>,
    pub thread: JoinHandle<T>,
}

impl<E, T> JobHandle<E, T> {
    /// Ask the job to stop at its next cancellation point.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Wait for the job's result. A panic in the job is returned as
    /// `Err` with the panic message.
    pub fn join(self) -> Result<T, String> {
        self.thread.join().map_err(|p| panic_message(&*p))
    }
}

/// Start `work` on a new thread named `ferrite-job-<id>`.
pub fn spawn<E, T, F>(work: F) -> std::io::Result<JobHandle<E, T>>
where
    E: Send + 'static,
    T: Send + 'static,
    F: FnOnce(&JobContext<E>) -> T + Send + 'static,
{
    let id = JobId::next();
    let cancel = CancelToken::new();
    let (tx, rx) = async_channel::unbounded();
    let cx = JobContext {
        id,
        cancel: cancel.clone(),
        events: tx,
    };
    let thread = std::thread::Builder::new()
        .name(format!("ferrite-job-{id}"))
        .spawn(move || work(&cx))?;
    Ok(JobHandle {
        id,
        cancel,
        events: rx,
        thread,
    })
}

/// A channel to steer running work with, such as the player's answers.
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    async_channel::unbounded()
}

/// Everything waiting in `events`, without blocking: the receiving side
/// takes a whole batch, folds it, and redraws once.
pub fn drain<E>(events: &Receiver<E>) -> Vec<E> {
    let mut out = Vec::new();
    while let Ok(e) = events.try_recv() {
        out.push(e);
    }
    out
}

fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "the job panicked".to_owned()
    }
}

/// Locks by name, for work that must not run twice at the same time on
/// the same thing (one writing job per profile, one install per Minecraft
/// version). Cheap to clone; clones share the locks.
#[derive(Clone, Default)]
pub struct KeyedLocks {
    inner: Arc<(Mutex<HashSet<String>>, Condvar)>,
}

/// Held lock; released on drop.
pub struct KeyGuard {
    locks: KeyedLocks,
    key: String,
}

impl KeyedLocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take the lock for `key`, waiting while another holder has it.
    pub fn lock(&self, key: &str) -> KeyGuard {
        let (set, cond) = &*self.inner;
        let mut held = set.lock().unwrap();
        while held.contains(key) {
            held = cond.wait(held).unwrap();
        }
        held.insert(key.to_owned());
        KeyGuard {
            locks: self.clone(),
            key: key.to_owned(),
        }
    }

    /// Take the lock for `key` if it is free.
    pub fn try_lock(&self, key: &str) -> Option<KeyGuard> {
        let mut held = self.inner.0.lock().unwrap();
        if !held.insert(key.to_owned()) {
            return None;
        }
        Some(KeyGuard {
            locks: self.clone(),
            key: key.to_owned(),
        })
    }

    pub fn is_locked(&self, key: &str) -> bool {
        self.inner.0.lock().unwrap().contains(key)
    }
}

impl Drop for KeyGuard {
    fn drop(&mut self) {
        let (set, cond) = &*self.locks.inner;
        set.lock().unwrap().remove(&self.key);
        cond.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn events_arrive_and_the_result_comes_back() {
        let job = spawn(|cx: &JobContext<u32>| {
            for i in 0..5 {
                cx.emit(i);
            }
            "done"
        })
        .unwrap();
        let events = job.events.clone();
        assert_eq!(job.join().unwrap(), "done");
        assert_eq!(drain(&events), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn cancel_reaches_the_job() {
        let job = spawn(|cx: &JobContext<()>| {
            while !cx.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            true
        })
        .unwrap();
        job.cancel();
        assert!(job.join().unwrap());
    }

    #[test]
    fn closed_receiver_does_not_stop_the_job() {
        let job = spawn(|cx: &JobContext<u8>| {
            std::thread::sleep(Duration::from_millis(20));
            cx.emit(1);
            7
        })
        .unwrap();
        let JobHandle { events, thread, .. } = job;
        drop(events);
        assert_eq!(thread.join().unwrap(), 7);
    }

    #[test]
    fn panics_are_reported() {
        let job = spawn(|_: &JobContext<()>| -> () { panic!("boom") }).unwrap();
        assert_eq!(job.join().unwrap_err(), "boom");
    }

    #[test]
    fn ids_are_unique() {
        let a = spawn(|_: &JobContext<()>| ()).unwrap();
        let b = spawn(|_: &JobContext<()>| ()).unwrap();
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn keyed_locks_serialise_the_same_key_only() {
        let locks = KeyedLocks::new();
        let a = locks.lock("1.21.1");
        assert!(locks.try_lock("1.21.1").is_none());
        let other = locks.try_lock("1.20.4");
        assert!(other.is_some());
        let l2 = locks.clone();
        let waiter = std::thread::spawn(move || {
            let _g = l2.lock("1.21.1");
            true
        });
        std::thread::sleep(Duration::from_millis(30));
        assert!(!waiter.is_finished());
        drop(a);
        assert!(waiter.join().unwrap());
        assert!(!locks.is_locked("1.21.1"));
    }
}
