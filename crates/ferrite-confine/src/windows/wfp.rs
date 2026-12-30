//! Filters of the Windows Filtering Platform for the connections of one
//! game's AppContainer: which addresses it may connect to, and which may
//! connect to it. Only an administrator, or a program running as the
//! system, may add them.
//!
//! The filters are in a sublayer of their own with the lowest weight, so
//! they can only take away: what Windows or another program's filters
//! block stays blocked.

use std::io;
use std::net::IpAddr;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::{
    FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_BYTE_ARRAY16, FWP_BYTE_ARRAY16_TYPE,
    FWP_CONDITION_VALUE0, FWP_IP_VERSION_V4, FWP_IP_VERSION_V6, FWP_MATCH_EQUAL, FWP_SID,
    FWP_UINT8, FWP_UINT16, FWP_UINT32, FWP_VALUE0, FWPM_CONDITION_ALE_PACKAGE_ID,
    FWPM_CONDITION_IP_PROTOCOL, FWPM_CONDITION_IP_REMOTE_ADDRESS, FWPM_CONDITION_IP_REMOTE_PORT,
    FWPM_ENGINE_COLLECT_NET_EVENTS, FWPM_FILTER_CONDITION0, FWPM_FILTER0,
    FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V6,
    FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
    FWPM_NET_EVENT_FLAG_IP_PROTOCOL_SET, FWPM_NET_EVENT_FLAG_IP_VERSION_SET,
    FWPM_NET_EVENT_FLAG_PACKAGE_ID_SET, FWPM_NET_EVENT_FLAG_REMOTE_ADDR_SET,
    FWPM_NET_EVENT_FLAG_REMOTE_PORT_SET, FWPM_NET_EVENT_SUBSCRIPTION0,
    FWPM_NET_EVENT_TYPE_CLASSIFY_DROP, FWPM_NET_EVENT3, FWPM_SESSION_FLAG_DYNAMIC, FWPM_SESSION0,
    FWPM_SUBLAYER0, FwpmEngineClose0, FwpmEngineOpen0, FwpmEngineSetOption0, FwpmFilterAdd0,
    FwpmFilterDeleteById0, FwpmNetEventSubscribe2, FwpmNetEventUnsubscribe0, FwpmSubLayerAdd0,
};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW};
use windows_sys::Win32::Security::PSID;
use windows_sys::core::GUID;

/// The sublayer of Ferrite's filters.
const SUBLAYER: GUID = GUID::from_u128(0x6b0c_5d2e_31a4_4c6e_9f3a_2e7d_1c48_ab01);
/// `RPC_C_AUTHN_WINNT`.
const AUTHN_WINNT: u32 = 10;
/// `FWP_E_ALREADY_EXISTS`.
const ALREADY_EXISTS: u32 = 0x8032_0009;

/// Which way a connection goes, seen from the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The game connects (or sends the first UDP packet).
    Out,
    /// Something connects to the game.
    In,
}

/// What one filter is about. `None` matches anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub direction: Direction,
    /// Which addresses: IPv4 or IPv6 decides the layer. With no address,
    /// both layers get a filter.
    pub remote: Option<IpAddr>,
    pub port: Option<u16>,
    /// 6 for TCP, 17 for UDP.
    pub protocol: Option<u8>,
}

/// A connection to the filtering engine. With `dynamic`, everything added
/// through it goes when it is closed, also when the program ends.
pub struct Engine(HANDLE);

// SAFETY: the engine handle may be used from any thread.
unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}

fn check(code: u32) -> io::Result<()> {
    match code {
        0 => Ok(()),
        // Win32 errors come as they are, the engine's own as FWP_E_*.
        c if c < 0x1_0000 => Err(io::Error::from_raw_os_error(c as i32)),
        c => Err(io::Error::other(format!(
            "Windows Filtering Platform error {c:#010x}"
        ))),
    }
}

impl Engine {
    pub fn open(dynamic: bool) -> io::Result<Self> {
        // SAFETY: plain C struct.
        let mut session: FWPM_SESSION0 = unsafe { std::mem::zeroed() };
        if dynamic {
            session.flags = FWPM_SESSION_FLAG_DYNAMIC;
        }
        let mut handle: HANDLE = null_mut();
        // SAFETY: valid pointers; the local engine.
        check(unsafe { FwpmEngineOpen0(null(), AUTHN_WINNT, null(), &session, &mut handle) })?;
        Ok(Self(handle))
    }

    fn handle(&self) -> HANDLE {
        self.0
    }

    /// Ferrite's sublayer, with the lowest weight, if it is not there yet.
    pub fn add_sublayer(&self) -> io::Result<()> {
        let mut name = wide("Ferrite game sandbox");
        // SAFETY: plain C struct.
        let mut sublayer: FWPM_SUBLAYER0 = unsafe { std::mem::zeroed() };
        sublayer.subLayerKey = SUBLAYER;
        sublayer.displayData.name = name.as_mut_ptr();
        sublayer.weight = 0;
        // SAFETY: the struct and its name live through the call.
        match unsafe { FwpmSubLayerAdd0(self.handle(), &sublayer, null_mut()) } {
            ALREADY_EXISTS => Ok(()),
            code => check(code),
        }
    }

    /// Add a filter for the container `package` (an `S-1-15-2-` SID): a
    /// permit or block for what `m` says, the heavier winning within
    /// Ferrite's sublayer. Gives the ids of the filters made.
    pub fn add(&self, package: &str, m: &Match, permit: bool, weight: u8) -> io::Result<Vec<u64>> {
        let sid = Sid::from_string(package)?;
        let layers: Vec<GUID> = match (m.direction, m.remote) {
            (Direction::Out, Some(IpAddr::V4(_))) => vec![FWPM_LAYER_ALE_AUTH_CONNECT_V4],
            (Direction::Out, Some(IpAddr::V6(_))) => vec![FWPM_LAYER_ALE_AUTH_CONNECT_V6],
            (Direction::Out, None) => {
                vec![
                    FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                    FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                ]
            }
            (Direction::In, Some(IpAddr::V4(_))) => vec![FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4],
            (Direction::In, Some(IpAddr::V6(_))) => vec![FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6],
            (Direction::In, None) => vec![
                FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4,
                FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
            ],
        };
        let mut v6 = FWP_BYTE_ARRAY16 {
            byteArray16: [0; 16],
        };
        let mut conditions = vec![condition(FWPM_CONDITION_ALE_PACKAGE_ID, FWP_SID, |v| {
            v.sid = sid.0.cast();
        })];
        match m.remote {
            Some(IpAddr::V4(ip)) => conditions.push(condition(
                FWPM_CONDITION_IP_REMOTE_ADDRESS,
                FWP_UINT32,
                |v| v.uint32 = u32::from(ip),
            )),
            Some(IpAddr::V6(ip)) => {
                v6.byteArray16 = ip.octets();
                let v6 = &mut v6 as *mut FWP_BYTE_ARRAY16;
                conditions.push(condition(
                    FWPM_CONDITION_IP_REMOTE_ADDRESS,
                    FWP_BYTE_ARRAY16_TYPE,
                    |v| v.byteArray16 = v6,
                ));
            }
            None => {}
        }
        if let Some(port) = m.port {
            conditions.push(condition(FWPM_CONDITION_IP_REMOTE_PORT, FWP_UINT16, |v| {
                v.uint16 = port;
            }));
        }
        if let Some(protocol) = m.protocol {
            conditions.push(condition(FWPM_CONDITION_IP_PROTOCOL, FWP_UINT8, |v| {
                v.uint8 = protocol;
            }));
        }
        let mut name = wide("Ferrite game sandbox");
        let mut ids = Vec::new();
        for layer in layers {
            // SAFETY: plain C struct.
            let mut filter: FWPM_FILTER0 = unsafe { std::mem::zeroed() };
            filter.displayData.name = name.as_mut_ptr();
            filter.layerKey = layer;
            filter.subLayerKey = SUBLAYER;
            filter.weight = FWP_VALUE0 {
                r#type: FWP_UINT8,
                // SAFETY: plain C union.
                Anonymous: unsafe { std::mem::zeroed() },
            };
            filter.weight.Anonymous.uint8 = weight.min(15);
            filter.numFilterConditions = conditions.len() as u32;
            filter.filterCondition = conditions.as_mut_ptr();
            filter.action.r#type = if permit {
                FWP_ACTION_PERMIT
            } else {
                FWP_ACTION_BLOCK
            };
            let mut id = 0u64;
            // SAFETY: the filter, its conditions and what they point to live
            // through the call.
            check(unsafe { FwpmFilterAdd0(self.handle(), &filter, null_mut(), &mut id) })?;
            ids.push(id);
        }
        Ok(ids)
    }

    pub fn remove(&self, id: u64) -> io::Result<()> {
        // SAFETY: a plain call with an id.
        check(unsafe { FwpmFilterDeleteById0(self.handle(), id) })
    }

    /// Call `told` for each connection that a filter blocked, until the
    /// [`Subscription`] is dropped. Has the engine keep such events.
    pub fn subscribe_blocked(
        self: &std::sync::Arc<Self>,
        told: Box<dyn Fn(Blocked) + Send + Sync>,
    ) -> io::Result<Subscription> {
        let mut on = FWP_VALUE0 {
            r#type: FWP_UINT32,
            // SAFETY: plain C union.
            Anonymous: unsafe { std::mem::zeroed() },
        };
        on.Anonymous.uint32 = 1;
        // SAFETY: a valid value for the option.
        check(unsafe { FwpmEngineSetOption0(self.handle(), FWPM_ENGINE_COLLECT_NET_EVENTS, &on) })?;
        let context = Box::into_raw(Box::new(told));
        // SAFETY: plain C struct; no template: every event.
        let subscription: FWPM_NET_EVENT_SUBSCRIPTION0 = unsafe { std::mem::zeroed() };
        let mut handle: HANDLE = null_mut();
        // SAFETY: `context` lives until the subscription is gone (see Drop).
        let code = unsafe {
            FwpmNetEventSubscribe2(
                self.handle(),
                &subscription,
                Some(on_event),
                context.cast(),
                &mut handle,
            )
        };
        if let Err(e) = check(code) {
            // SAFETY: made above and not handed out.
            drop(unsafe { Box::from_raw(context) });
            return Err(e);
        }
        Ok(Subscription {
            engine: self.clone(),
            handle,
            context,
        })
    }
}

/// A connection of a game's container that a filter blocked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    /// The container's SID as text.
    pub package: String,
    pub remote: IpAddr,
    pub port: u16,
    pub protocol: u8,
}

type Told = Box<dyn Fn(Blocked) + Send + Sync>;

/// Events of blocked connections, until it is dropped.
pub struct Subscription {
    engine: std::sync::Arc<Engine>,
    handle: HANDLE,
    context: *mut Told,
}

// SAFETY: the handle and the context are only used by the engine and Drop.
unsafe impl Send for Subscription {}
unsafe impl Sync for Subscription {}

impl Drop for Subscription {
    fn drop(&mut self) {
        // SAFETY: the subscription is ours; after this call no callback runs.
        unsafe { FwpmNetEventUnsubscribe0(self.engine.handle(), self.handle) };
        // SAFETY: made in `subscribe_blocked`, no longer used.
        drop(unsafe { Box::from_raw(self.context) });
    }
}

unsafe extern "system" fn on_event(context: *mut core::ffi::c_void, event: *const FWPM_NET_EVENT3) {
    // SAFETY: the engine gives a valid event, and `context` is the Told
    // given with the subscription.
    let (event, told) = unsafe { (&*event, &*(context as *const Told)) };
    if event.r#type != FWPM_NET_EVENT_TYPE_CLASSIFY_DROP {
        return;
    }
    let h = &event.header;
    let needed = FWPM_NET_EVENT_FLAG_PACKAGE_ID_SET
        | FWPM_NET_EVENT_FLAG_REMOTE_ADDR_SET
        | FWPM_NET_EVENT_FLAG_IP_VERSION_SET;
    if h.flags & needed != needed || h.packageSid.is_null() {
        return;
    }
    // SAFETY: the union member that the IP version says.
    let remote = unsafe {
        match h.ipVersion {
            FWP_IP_VERSION_V4 => IpAddr::from(std::net::Ipv4Addr::from(h.Anonymous2.remoteAddrV4)),
            FWP_IP_VERSION_V6 => IpAddr::from(h.Anonymous2.remoteAddrV6.byteArray16),
            _ => return,
        }
    };
    let Some(package) = sid_text(h.packageSid.cast()) else {
        return;
    };
    let port = match h.flags & FWPM_NET_EVENT_FLAG_REMOTE_PORT_SET {
        0 => 0,
        _ => h.remotePort,
    };
    let protocol = match h.flags & FWPM_NET_EVENT_FLAG_IP_PROTOCOL_SET {
        0 => 0,
        _ => h.ipProtocol,
    };
    told(Blocked {
        package,
        remote,
        port,
        protocol,
    });
}

/// A SID as text, such as `S-1-15-2-...`.
pub(crate) fn sid_text(sid: PSID) -> Option<String> {
    let mut text: *mut u16 = null_mut();
    // SAFETY: a valid SID and out pointer.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return None;
    }
    let mut len = 0;
    // SAFETY: a NUL-terminated string from the conversion.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` characters were just read.
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    // SAFETY: allocated with LocalAlloc by the conversion.
    unsafe { windows_sys::Win32::Foundation::LocalFree(text.cast()) };
    Some(s)
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: the handle came from FwpmEngineOpen0 and is closed once.
        unsafe { FwpmEngineClose0(self.0) };
    }
}

fn condition(
    key: GUID,
    kind: i32,
    set: impl FnOnce(
        &mut windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::FWP_CONDITION_VALUE0_0,
    ),
) -> FWPM_FILTER_CONDITION0 {
    // SAFETY: plain C structs.
    let mut value: FWP_CONDITION_VALUE0 = unsafe { std::mem::zeroed() };
    value.r#type = kind;
    set(&mut value.Anonymous);
    FWPM_FILTER_CONDITION0 {
        fieldKey: key,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: value,
    }
}

/// A SID made from its text.
struct Sid(PSID);

impl Sid {
    fn from_string(s: &str) -> io::Result<Self> {
        let w = wide(s);
        let mut sid: PSID = null_mut();
        // SAFETY: NUL-terminated input, valid out pointer.
        if unsafe { ConvertStringSidToSidW(w.as_ptr(), &mut sid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(sid))
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: allocated with LocalAlloc by the conversion.
        unsafe { windows_sys::Win32::Foundation::LocalFree(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
