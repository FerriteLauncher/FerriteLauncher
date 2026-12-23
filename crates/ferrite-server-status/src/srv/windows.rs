//! Asks Windows.

use std::ptr;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::NetworkManagement::Dns::{
    DNS_QUERY_STANDARD, DNS_RECORDW, DnsFree, DnsFreeRecordList, DnsQuery_W,
};

use super::{Record, TYPE_SRV};

pub(super) fn look_up(name: &str) -> Vec<Record> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut first: *mut DNS_RECORDW = ptr::null_mut();
    // SAFETY: `name` ends with a zero and outlives the call, which writes a
    // list of records to `first` (its type is that of the ANSI variant in
    // every variant of the function).
    let result = unsafe {
        DnsQuery_W(
            name.as_ptr(),
            TYPE_SRV,
            DNS_QUERY_STANDARD,
            ptr::null_mut(),
            (&raw mut first).cast(),
            ptr::null_mut(),
        )
    };
    if result != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut records = Vec::new();
    let mut at: *const DNS_RECORDW = first;
    // SAFETY: Windows made the list; each record is valid until it is
    // freed, and the one of this type holds an SRV value.
    while let Some(record) = unsafe { at.as_ref() } {
        if record.wType == TYPE_SRV {
            let srv = unsafe { &record.Data.SRV };
            records.push(Record {
                priority: srv.wPriority,
                weight: srv.wWeight,
                port: srv.wPort,
                host: unsafe { text(srv.pNameTarget) },
            });
        }
        at = record.pNext;
    }
    // SAFETY: the list came from `DnsQuery_W` and is not used after this.
    unsafe { DnsFree(first.cast(), DnsFreeRecordList) };
    records
}

/// # Safety
/// `text` is null or points to characters that end with a zero.
unsafe fn text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let length = (0..).take_while(|i| unsafe { *text.add(*i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}
