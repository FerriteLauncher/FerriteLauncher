//! Asks macOS, through the DNS part of Bonjour (`dns_sd.h`). A DNS server
//! asked directly would often be one in the local network, for which macOS
//! asks the user's permission.

use std::cell::{Cell, RefCell};
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;
use std::time::{Duration, Instant};

use super::{Record, TYPE_SRV, read_value};

/// How long the answer is waited for.
const WAIT: Duration = Duration::from_secs(3);
/// Also tell when there is no such entry, instead of waiting for one.
const RETURN_INTERMEDIATES: u32 = 0x1000;
const MORE_COMING: u32 = 0x1;
const CLASS_INTERNET: u16 = 1;
const POLLIN: i16 = 1;

type ServiceRef = *mut c_void;
type Reply = unsafe extern "C" fn(
    service: ServiceRef,
    flags: u32,
    interface: u32,
    error: i32,
    name: *const c_char,
    kind: u16,
    class: u16,
    length: u16,
    value: *const c_void,
    ttl: u32,
    context: *mut c_void,
);

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

// All of it is in libSystem, which every program has.
unsafe extern "C" {
    fn DNSServiceQueryRecord(
        service: *mut ServiceRef,
        flags: u32,
        interface: u32,
        name: *const c_char,
        kind: u16,
        class: u16,
        reply: Reply,
        context: *mut c_void,
    ) -> i32;
    fn DNSServiceRefSockFD(service: ServiceRef) -> c_int;
    fn DNSServiceProcessResult(service: ServiceRef) -> i32;
    fn DNSServiceRefDeallocate(service: ServiceRef);
    fn poll(fds: *mut PollFd, count: u32, timeout: c_int) -> c_int;
}

/// What `reply` was told so far.
#[derive(Default)]
struct Answer {
    records: RefCell<Vec<Record>>,
    done: Cell<bool>,
}

unsafe extern "C" fn reply(
    _service: ServiceRef,
    flags: u32,
    _interface: u32,
    error: i32,
    _name: *const c_char,
    kind: u16,
    _class: u16,
    length: u16,
    value: *const c_void,
    _ttl: u32,
    context: *mut c_void,
) {
    // SAFETY: the context is the `Answer` that `look_up` lends for as long
    // as the service exists, on the same thread.
    let answer = unsafe { &*context.cast::<Answer>() };
    if error == 0 && kind == TYPE_SRV && !value.is_null() {
        // SAFETY: the value has `length` bytes for the time of the call.
        let value = unsafe { std::slice::from_raw_parts(value.cast::<u8>(), length.into()) };
        answer.records.borrow_mut().extend(read_value(value, 0));
    }
    // An alias on the way to the entry comes on its own.
    let is_last = flags & MORE_COMING == 0 && (error != 0 || kind == TYPE_SRV);
    answer.done.set(is_last);
}

pub(super) fn look_up(name: &str) -> Vec<Record> {
    let Ok(name) = CString::new(name) else {
        return Vec::new();
    };
    let answer = Answer::default();
    let mut service: ServiceRef = ptr::null_mut();
    // SAFETY: the pointers are valid for the call; the context is used by
    // `reply` only while `DNSServiceProcessResult` runs below.
    let error = unsafe {
        DNSServiceQueryRecord(
            &raw mut service,
            RETURN_INTERMEDIATES,
            0,
            name.as_ptr(),
            TYPE_SRV,
            CLASS_INTERNET,
            reply,
            (&raw const answer).cast_mut().cast(),
        )
    };
    if error != 0 {
        return Vec::new();
    }
    let end = Instant::now() + WAIT;
    // SAFETY: `service` is valid until it is given back after the loop, and
    // `answer` outlives it.
    unsafe {
        while !answer.done.get() {
            let left = end.saturating_duration_since(Instant::now());
            let mut fd = PollFd {
                fd: DNSServiceRefSockFD(service),
                events: POLLIN,
                revents: 0,
            };
            // Without an answer to read, the next call would wait for one.
            let ready = !left.is_zero() && poll(&raw mut fd, 1, left.as_millis() as c_int) > 0;
            if !ready || DNSServiceProcessResult(service) != 0 {
                break;
            }
        }
        DNSServiceRefDeallocate(service);
    }
    answer.records.into_inner()
}
