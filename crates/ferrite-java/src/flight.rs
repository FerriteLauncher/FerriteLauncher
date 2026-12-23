//! Javas being run right now, so that two threads asking about the same
//! Java at once run it only once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};

enum State<T> {
    Running,
    Done(T),
    /// The thread running it panicked.
    GivenUp,
}

/// One run of a Java, for the threads that wait for its answer.
struct Flight<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

/// The programs being run, by path.
pub(crate) struct Flights<T: 'static>(LazyLock<Mutex<HashMap<PathBuf, Arc<Flight<T>>>>>);

/// Who runs a program.
pub(crate) enum Turn<'a, T: 'static> {
    /// The caller, who hands the answer to [`Pilot::land`].
    Mine(Pilot<'a, T>),
    /// Another thread did; its answer, if it got one.
    Theirs(Option<T>),
}

pub(crate) struct Pilot<'a, T: 'static> {
    flights: &'a Flights<T>,
    path: PathBuf,
    flight: Arc<Flight<T>>,
}

impl<T: Clone> Flights<T> {
    pub(crate) const fn new() -> Self {
        Self(LazyLock::new(Default::default))
    }

    /// Take the turn to run `path`, or wait for the thread that has it.
    pub(crate) fn join(&self, path: &Path) -> Turn<'_, T> {
        let mut flying = lock(&self.0);
        let Some(flight) = flying.get(path).cloned() else {
            let flight = Arc::new(Flight {
                state: Mutex::new(State::Running),
                changed: Condvar::new(),
            });
            flying.insert(path.to_owned(), flight.clone());
            return Turn::Mine(Pilot {
                flights: self,
                path: path.to_owned(),
                flight,
            });
        };
        drop(flying);
        let state = flight
            .changed
            .wait_while(lock(&flight.state), |s| matches!(s, State::Running))
            .unwrap_or_else(PoisonError::into_inner);
        Turn::Theirs(match &*state {
            State::Done(answer) => Some(answer.clone()),
            State::Running | State::GivenUp => None,
        })
    }
}

impl<T> Pilot<'_, T> {
    pub(crate) fn land(self, answer: T) {
        *lock(&self.flight.state) = State::Done(answer);
    }
}

impl<T> Drop for Pilot<'_, T> {
    fn drop(&mut self) {
        lock(&self.flights.0).remove(&self.path);
        let mut state = lock(&self.flight.state);
        if matches!(*state, State::Running) {
            *state = State::GivenUp;
        }
        drop(state);
        self.flight.changed.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
