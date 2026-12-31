//! The Windows API part: the AppContainer, access list entries and
//! starting the game with `CreateProcessW`.

use std::fs::File;
use std::io;
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    GetLastError, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LocalFree,
    SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, NO_MULTIPLE_TRUSTEE,
    SE_FILE_OBJECT, SE_OBJECT_TYPE, SE_WINDOW_OBJECT, SetEntriesInAclW, SetSecurityInfo,
    TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_FLAGS, ACE_HEADER, ACL, CreateRestrictedToken,
    DACL_SECURITY_INFORMATION, EqualSid, FreeSid, GetAce, GetSecurityDescriptorControl,
    GetTokenInformation, InitializeSecurityDescriptor, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID,
    SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SECURITY_CAPABILITIES, SECURITY_DESCRIPTOR,
    SID_AND_ATTRIBUTES, SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetKernelObjectSecurity,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_GROUPS, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER, TokenGroups, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JobObjectBasicUIRestrictions, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::StationsAndDesktops::GetProcessWindowStation;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};

use crate::windows::{
    ALL_APPLICATION_PACKAGES, Grant, Prepared, READ_RIGHTS, WRITE_RIGHTS, capabilities,
    command_line, container_name, environment_block,
};

/// `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)`.
const HRESULT_ALREADY_EXISTS: i32 = 0x8007_00B7_u32 as i32;
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const INHERIT_ONLY_ACE: u8 = 0x08;
const SE_GROUP_ENABLED: u32 = 0x04;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
/// Attributes of the groups of a token that let nobody in: those that only
/// keep out, and the integrity level (`SE_GROUP_USE_FOR_DENY_ONLY`,
/// `SE_GROUP_INTEGRITY`).
const NOT_FOR_ACCESS: u32 = 0x10 | 0x20;
/// The right to a window station that Windows asks for before a program
/// moves the cursor or keeps it in an area (winuser.h).
const WINSTA_WRITEATTRIBUTES: u32 = 0x10;

/// A sandboxed game that was started.
pub struct Child {
    pub process: Process,
    /// Its input, if one was asked for.
    pub stdin: Option<File>,
    pub stdout: File,
    pub stderr: File,
}

/// The game process and the job holding it (and any process it starts).
pub struct Process {
    process: OwnedHandle,
    job: OwnedHandle,
    id: u32,
}

impl Process {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.wait_for(0)
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.wait_for(INFINITE)?
            .ok_or_else(|| io::Error::other("the game process did not exit"))
    }

    /// End the game and every process it started.
    pub fn kill(&mut self) -> io::Result<()> {
        // SAFETY: the job handle is owned and valid.
        check(unsafe { TerminateJobObject(raw(&self.job), 1) })
    }

    fn wait_for(&mut self, millis: u32) -> io::Result<Option<ExitStatus>> {
        // SAFETY: the process handle is owned and valid.
        match unsafe { WaitForSingleObject(raw(&self.process), millis) } {
            WAIT_OBJECT_0 => {
                let mut code = 0u32;
                // SAFETY: as above; `code` is a valid out pointer.
                check(unsafe { GetExitCodeProcess(raw(&self.process), &mut code) })?;
                Ok(Some(ExitStatus::from_raw(code)))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

/// Make every path of `prepared` usable for its container and start
/// `program` inside it.
pub fn spawn(
    prepared: &Prepared,
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    input: bool,
) -> io::Result<Child> {
    if !prepared.contained {
        return spawn_marked(prepared, program, args, cwd, env, input);
    }
    let container = container_sid(&prepared.name)?;
    let everyone_app = Sid::from_string(ALL_APPLICATION_PACKAGES)?;
    for g in &prepared.grants {
        match grant(&container, &everyone_app, g) {
            Err(e) if !g.required && e.kind() == io::ErrorKind::NotFound => {}
            r => r.map_err(|e| context(e, &g.path))?,
        }
    }

    let caps = capabilities(prepared.network)
        .iter()
        .map(|s| Sid::from_string(s))
        .collect::<io::Result<Vec<_>>>()?;
    let mut cap_attrs: Vec<SID_AND_ATTRIBUTES> = caps
        .iter()
        .map(|s| SID_AND_ATTRIBUTES {
            Sid: s.ptr,
            Attributes: SE_GROUP_ENABLED,
        })
        .collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: container.ptr,
        Capabilities: if cap_attrs.is_empty() {
            null_mut()
        } else {
            cap_attrs.as_mut_ptr()
        },
        CapabilityCount: cap_attrs.len() as u32,
        Reserved: 0,
    };

    let security = (&security as *const SECURITY_CAPABILITIES).cast();
    let security = (
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
        security,
        size_of::<SECURITY_CAPABILITIES>(),
    );
    start(program, args, cwd, env, input, Some(security), None, true)
}

/// Start `program` outside of any container, with a token that carries the
/// mark of the game: the user's, restricted to all that the user is and the
/// mark. So it gets what the user gets, and can be told from the user's other
/// programs. Windows gives a copy to whatever the game starts, and no program
/// can put it down. Only TLS of Windows' own (Schannel) has no credentials for
/// such a token; Java brings its own.
fn spawn_marked(
    prepared: &Prepared,
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    input: bool,
) -> io::Result<Child> {
    let mark = crate::windows::mark(&prepared.name)
        .ok_or_else(|| io::Error::other("a game without a name"))?;
    let token = marked_token(&mark)?;
    start(program, args, cwd, env, input, None, Some(&token), false)
}

fn marked_token(mark: &str) -> io::Result<OwnedHandle> {
    let mut token: HANDLE = null_mut();
    let rights = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY;
    // SAFETY: the current process and a valid out pointer.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), rights, &mut token) })?;
    // SAFETY: a new handle we own.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mark = Sid::from_string(mark)?;
    let user = token_info(raw(&token), TokenUser)?;
    let groups = token_groups(raw(&token), TokenGroups)?;
    // SAFETY: GetTokenInformation wrote a TOKEN_USER at the start.
    let user = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let sids: Vec<SID_AND_ATTRIBUTES> = std::iter::once(user)
        .chain(
            (groups.sids())
                .filter(|g| g.Attributes & NOT_FOR_ACCESS == 0)
                .map(|g| g.Sid),
        )
        .chain([mark.ptr])
        .map(|sid| SID_AND_ATTRIBUTES {
            Sid: sid,
            Attributes: 0,
        })
        .collect();
    let mut marked: HANDLE = null_mut();
    // SAFETY: a valid token, a list of valid SIDs with its length, and a
    // valid out pointer; nothing is taken away.
    check(unsafe {
        CreateRestrictedToken(
            raw(&token),
            0,
            0,
            null(),
            0,
            null(),
            sids.len() as u32,
            sids.as_ptr(),
            &mut marked,
        )
    })?;
    // SAFETY: a new handle we own.
    Ok(unsafe { OwnedHandle::from_raw_handle(marked) })
}

/// What Windows says about a token, for the kind `class`.
fn token_info(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
    let mut info = vec![0u64; 512];
    loop {
        let mut len = 0u32;
        let size = (info.len() * 8) as u32;
        // SAFETY: the buffer has the size given.
        let ok =
            unsafe { GetTokenInformation(token, class, info.as_mut_ptr().cast(), size, &mut len) };
        if ok != 0 {
            return Ok(info);
        }
        if len <= size {
            return Err(io::Error::last_os_error());
        }
        info.resize((len as usize).div_ceil(8), 0);
    }
}

/// SIDs of a token, with what they point to.
pub(super) struct Groups(Vec<u64>);

impl Groups {
    pub fn sids(&self) -> impl Iterator<Item = &SID_AND_ATTRIBUTES> {
        // SAFETY: the buffer starts with a TOKEN_GROUPS, whose list has the
        // length that it says.
        unsafe {
            let groups = self.0.as_ptr().cast::<TOKEN_GROUPS>();
            std::slice::from_raw_parts(
                (&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>(),
                (*groups).GroupCount as usize,
            )
        }
        .iter()
    }
}

/// The groups of `token`, or the SIDs that it is restricted to.
pub(super) fn token_groups(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Groups> {
    token_info(token, class).map(Groups)
}

/// Start `program`, either with an attribute that puts it into a container or
/// with a token. A `limited` one is kept from what concerns the whole
/// session.
#[expect(clippy::too_many_arguments, reason = "what Windows takes")]
fn start(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    input: bool,
    security: Option<(u32, *const core::ffi::c_void, usize)>,
    token: Option<&OwnedHandle>,
    limited: bool,
) -> io::Result<Child> {
    let (out_read, out_write) = pipe()?;
    let (err_read, err_write) = pipe()?;
    let (stdin, in_read) = if input {
        let (read, write) = pipe()?;
        (Some(File::from(write)), read)
    } else {
        let null = File::options().read(true).write(true).open("NUL")?;
        (None, null.into())
    };
    for h in [&out_write, &err_write, &in_read] {
        // SAFETY: the handle is owned and valid.
        check(unsafe { SetHandleInformation(raw(h), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
    }
    // Only these three handles are inherited, whatever else the launcher
    // has open.
    let inherited: [HANDLE; 3] = [raw(&in_read), raw(&out_write), raw(&err_write)];

    let mut attributes = AttributeList::new(2)?;
    if let Some((attribute, value, size)) = security {
        attributes.set(attribute, value, size)?;
    }
    attributes.set(
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        inherited.as_ptr().cast(),
        size_of_val(&inherited),
    )?;

    // SAFETY: plain C structs, all-zero is a valid start.
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherited[0];
    startup.StartupInfo.hStdOutput = inherited[1];
    startup.StartupInfo.hStdError = inherited[2];
    startup.lpAttributeList = attributes.ptr;

    let program_str = program.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the Java path is not valid Unicode",
        )
    })?;
    let application = wide_path(program);
    let mut line: Vec<u16> = command_line(program_str, args)
        .encode_utf16()
        .chain([0])
        .collect();
    let environment = environment_block(env);
    let directory = wide_path(cwd);
    let mut info = PROCESS_INFORMATION::default();
    let flags = EXTENDED_STARTUPINFO_PRESENT
        | CREATE_UNICODE_ENVIRONMENT
        | CREATE_SUSPENDED
        | ferrite_process::command::creation_flags();
    let (application, line) = (application.as_ptr(), line.as_mut_ptr());
    let (environment, directory) = (environment.as_ptr().cast(), directory.as_ptr());
    let startup = &raw const startup.StartupInfo;
    // SAFETY: every pointer refers to a live, NUL-terminated buffer or a
    // struct initialised above; the attribute list, what the caller put into
    // it and the inherited handles outlive the call.
    check(unsafe {
        match token {
            Some(token) => CreateProcessAsUserW(
                raw(token),
                application,
                line,
                null(),
                null(),
                1,
                flags,
                environment,
                directory,
                startup,
                &mut info,
            ),
            None => CreateProcessW(
                application,
                line,
                null(),
                null(),
                1,
                flags,
                environment,
                directory,
                startup,
                &mut info,
            ),
        }
    })?;
    // SAFETY: CreateProcessW returned these handles to us.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    drop(attributes);

    // The process is still suspended: put it in the job before any of
    // its code runs, and kill it if that fails.
    let started = job(limited).and_then(|job| {
        // SAFETY: both handles are owned and valid.
        check(unsafe { AssignProcessToJobObject(raw(&job), raw(&process)) })?;
        // SAFETY: the thread handle is owned and valid.
        if unsafe { ResumeThread(raw(&thread)) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    });
    let job = match started {
        Ok(job) => job,
        Err(e) => {
            // SAFETY: the process handle is owned and valid.
            unsafe { TerminateProcess(raw(&process), 1) };
            return Err(e);
        }
    };
    // Close our copies of the game's ends so reads end when it exits.
    drop((out_write, err_write, in_read));

    Ok(Child {
        process: Process {
            process,
            job,
            id: info.dwProcessId,
        },
        stdin,
        stdout: File::from(out_read),
        stderr: File::from(err_read),
    })
}

/// A job, with which the game and what it starts can be ended together. A
/// `limited` one keeps them from switching desktops, logging the user off and
/// changing system-wide settings.
fn job(limited: bool) -> io::Result<OwnedHandle> {
    // SAFETY: no name and default security.
    let h = unsafe { CreateJobObjectW(null(), null()) };
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle we own.
    let job = unsafe { OwnedHandle::from_raw_handle(h) };
    if !limited {
        return Ok(job);
    }
    let limits = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_EXITWINDOWS
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
    };
    // SAFETY: `limits` is the struct this information class expects.
    check(unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectBasicUIRestrictions,
            (&limits as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
            size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
        )
    })?;
    Ok(job)
}

pub(crate) fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read: HANDLE = null_mut();
    let mut write: HANDLE = null_mut();
    // SAFETY: valid out pointers; default (not inheritable) security.
    check(unsafe { CreatePipe(&mut read, &mut write, null(), 0) })?;
    // SAFETY: CreatePipe returned two new handles.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}

struct AttributeList {
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
    _buffer: Vec<u64>,
}

impl AttributeList {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0usize;
        // SAFETY: asking for the size only; this call fails by design.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let ptr: LPPROC_THREAD_ATTRIBUTE_LIST = buffer.as_mut_ptr().cast();
        // SAFETY: `buffer` has at least `size` bytes and is 8-aligned.
        check(unsafe { InitializeProcThreadAttributeList(ptr, count, 0, &mut size) })?;
        Ok(AttributeList {
            ptr,
            _buffer: buffer,
        })
    }

    fn set(
        &mut self,
        attribute: u32,
        value: *const core::ffi::c_void,
        size: usize,
    ) -> io::Result<()> {
        // SAFETY: the list is initialised; the caller keeps `value` alive
        // until the process is created.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.ptr,
                0,
                attribute as usize,
                value,
                size,
                null_mut(),
                null(),
            )
        })
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`.
        unsafe { DeleteProcThreadAttributeList(self.ptr) };
    }
}

/// A SID and how to free it.
struct Sid {
    ptr: PSID,
    local: bool,
}

impl Sid {
    fn from_string(s: &str) -> io::Result<Sid> {
        let w = wide(s);
        let mut ptr: PSID = null_mut();
        // SAFETY: NUL-terminated input, valid out pointer.
        check(unsafe { ConvertStringSidToSidW(w.as_ptr(), &mut ptr) })?;
        Ok(Sid { ptr, local: true })
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: allocated by the function matching `local`.
        unsafe {
            if self.local {
                LocalFree(self.ptr);
            } else {
                FreeSid(self.ptr);
            }
        }
    }
}

/// Memory the security functions allocate with `LocalAlloc`.
struct Local(*mut core::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated with LocalAlloc by the API that returned it.
            unsafe { LocalFree(self.0) };
        }
    }
}

/// The SID of the container `name`, creating its profile the first time.
fn container_sid(name: &str) -> io::Result<Sid> {
    let name_w = wide(name);
    let display = wide("Ferrite game sandbox");
    let description = wide("Minecraft started by the Ferrite launcher with the sandbox on");
    let mut ptr: PSID = null_mut();
    // SAFETY: NUL-terminated strings, no capabilities, valid out pointer.
    let hr = unsafe {
        CreateAppContainerProfile(
            name_w.as_ptr(),
            display.as_ptr(),
            description.as_ptr(),
            null(),
            0,
            &mut ptr,
        )
    };
    if hr == HRESULT_ALREADY_EXISTS {
        // SAFETY: as above.
        let hr = unsafe { DeriveAppContainerSidFromAppContainerName(name_w.as_ptr(), &mut ptr) };
        if hr < 0 {
            return Err(hresult(hr));
        }
    } else if hr < 0 {
        return Err(hresult(hr));
    }
    Ok(Sid { ptr, local: false })
}

fn hresult(hr: i32) -> io::Error {
    let code = hr as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        io::Error::other(format!("Windows error {code:#010x}"))
    }
}

/// Let the games of the container `name` move the cursor and keep it in
/// their window, as every game does that turns the view with the mouse.
///
/// Windows asks for the right to change the settings of the window station
/// for that, which it gives to every program but those in an AppContainer.
/// It asks for the same right before a program swaps the mouse buttons,
/// changes the time of a double click, how fast the text cursor blinks or
/// how cursors look, and registers hot keys; no narrower one exists. The
/// entry is gone when the user logs off.
pub fn allow_the_cursor(name: &str) -> io::Result<()> {
    let container = container_sid(name)?;
    // SAFETY: a plain call. The handle is the process's own and stays open.
    let station = unsafe { GetProcessWindowStation() };
    if station.is_null() {
        return Err(io::Error::last_os_error());
    }
    let (old, _descriptor) = dacl(station, SE_WINDOW_OBJECT)?;
    if list_allows(old, &[&container], WINSTA_WRITEATTRIBUTES) {
        return Ok(());
    }
    let new = with_entry(old, &container, WINSTA_WRITEATTRIBUTES, NO_INHERITANCE)?;
    // SAFETY: a valid handle and a valid list; nothing else is changed.
    let err = unsafe {
        SetSecurityInfo(
            station,
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new.0.cast(),
            null(),
        )
    };
    match err {
        0 => Ok(()),
        _ => Err(io::Error::from_raw_os_error(err as i32)),
    }
}

/// Whether the container of `game_dir` may read `path`, or also write to it,
/// by an entry like those that [`grant`] adds. For what is not there, the
/// folder that it would be in decides.
pub fn is_open(game_dir: &Path, path: &Path, write: bool) -> io::Result<bool> {
    let container = container_sid(&container_name(game_dir))?;
    let everyone_app = Sid::from_string(ALL_APPLICATION_PACKAGES)?;
    let rights = if write { WRITE_RIGHTS } else { READ_RIGHTS };
    for path in path.ancestors() {
        match open(path, READ_CONTROL, false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            handle => return allows(&handle?, &[&container, &everyone_app], rights),
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// Give the container access to `g.path` and everything below it.
///
/// The top path comes from the launcher and is resolved normally. Below
/// it, links (symbolic links, junctions) are never followed and files
/// with more than one hard link are left alone, since an entry added to
/// them would also apply to files outside the folder. Children are done
/// before the top path, so a top path that already has the entry means
/// the whole tree was done; files created later inherit the entry.
///
/// A file that is moved into a folder keeps the access list it had, and
/// users move mods and worlds into the game directory. So the folders that
/// the game writes to are looked through each time.
fn grant(container: &Sid, everyone_app: &Sid, g: &Grant) -> io::Result<()> {
    let root = std::fs::canonicalize(&g.path)?;
    let handle = open(&root, READ_CONTROL, false)?;
    let done = allows(&handle, &[container, everyone_app], g.rights)?;
    let writable = g.rights & WRITE_RIGHTS == WRITE_RIGHTS;
    if done && !writable {
        return Ok(());
    }
    let is_dir = file_info(&handle)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    drop(handle);
    if is_dir {
        grant_children(&root, container, g.rights, writable)?;
    }
    if done {
        return Ok(());
    }
    let handle = open(&root, READ_CONTROL | WRITE_DAC, false)?;
    add_entry(&handle, container, g.rights, is_dir)
}

/// Give the container access to what is in `dir`. With `all`, folders that
/// have the entry already are looked through too.
fn grant_children(dir: &Path, container: &Sid, rights: u32, all: bool) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let handle = open(&path, READ_CONTROL | WRITE_DAC, true).map_err(|e| context(e, &path))?;
        let info = file_info(&handle)?;
        let is_dir = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (!is_dir && info.nNumberOfLinks > 1)
        {
            continue;
        }
        let done = allows(&handle, &[container], rights)?;
        if is_dir && (all || !done) {
            grant_children(&path, container, rights, all)?;
        }
        if done {
            continue;
        }
        add_entry(&handle, container, rights, is_dir).map_err(|e| context(e, &path))?;
    }
    Ok(())
}

fn open(path: &Path, access: u32, no_follow: bool) -> io::Result<OwnedHandle> {
    let w = wide_path(path);
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if no_follow {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    // SAFETY: NUL-terminated path; no template.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            flags,
            null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle we own.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}

fn file_info(handle: &OwnedHandle) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    // SAFETY: plain C struct.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    // SAFETY: valid handle and out pointer.
    check(unsafe { GetFileInformationByHandle(raw(handle), &mut info) })?;
    Ok(info)
}

/// The access list of `handle` with its security descriptor (which owns
/// the list's memory).
fn dacl(handle: HANDLE, kind: SE_OBJECT_TYPE) -> io::Result<(*mut ACL, Local)> {
    let mut list: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: valid handle and out pointers.
    let err = unsafe {
        GetSecurityInfo(
            handle,
            kind,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut list,
            null_mut(),
            &mut descriptor,
        )
    };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    Ok((list, Local(descriptor)))
}

/// Whether an allow entry for one of `sids` already covers `rights` on
/// the object itself.
fn allows(handle: &OwnedHandle, sids: &[&Sid], rights: u32) -> io::Result<bool> {
    let (list, _descriptor) = dacl(raw(handle), SE_FILE_OBJECT)?;
    Ok(list_allows(list, sids, rights))
}

/// The same for an access list, which has to be a live one.
fn list_allows(list: *mut ACL, sids: &[&Sid], rights: u32) -> bool {
    if list.is_null() {
        // No access list at all: everyone has full access.
        return true;
    }
    // SAFETY: `list` points into the live descriptor.
    let count = unsafe { (*list).AceCount };
    for i in 0..u32::from(count) {
        let mut ace: *mut core::ffi::c_void = null_mut();
        // SAFETY: index within AceCount; valid out pointer.
        if unsafe { GetAce(list, i, &mut ace) } == 0 {
            continue;
        }
        // SAFETY: GetAce returned a pointer to an entry of the list.
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED_ACE_TYPE || header.AceFlags & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        // SAFETY: an allow entry has this layout; the SID starts at SidStart.
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        if allowed.Mask & rights != rights {
            continue;
        }
        let sid = (&allowed.SidStart as *const u32).cast_mut().cast();
        // SAFETY: both are valid SIDs.
        if sids.iter().any(|s| unsafe { EqualSid(sid, s.ptr) } != 0) {
            return true;
        }
    }
    false
}

/// The entries of `old`, which has to be a live list, and one more that
/// gives the container `rights`.
fn with_entry(
    old: *mut ACL,
    container: &Sid,
    rights: u32,
    inheritance: ACE_FLAGS,
) -> io::Result<Local> {
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: inheritance,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: container.ptr.cast(),
        },
    };
    let mut new: *mut ACL = null_mut();
    // SAFETY: one valid entry; `old` is live, says the caller.
    let err = unsafe { SetEntriesInAclW(1, &entry, old, &mut new) };
    if err != 0 {
        return Err(io::Error::from_raw_os_error(err as i32));
    }
    Ok(Local(new.cast()))
}

/// Add an allow entry for `container` to the object behind `handle`
/// only. Unlike `SetSecurityInfo`, this does not walk into the folder's
/// children (which might follow links); [`grant_children`] does that.
fn add_entry(handle: &OwnedHandle, container: &Sid, rights: u32, is_dir: bool) -> io::Result<()> {
    let (old, descriptor) = dacl(raw(handle), SE_FILE_OBJECT)?;
    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: a valid descriptor and out pointers.
    check(unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) })?;

    let inheritance = if is_dir {
        SUB_CONTAINERS_AND_OBJECTS_INHERIT
    } else {
        NO_INHERITANCE
    };
    let new = with_entry(old, container, rights, inheritance)?;

    // SAFETY: plain C struct, initialised by the next call.
    let mut sd: SECURITY_DESCRIPTOR = unsafe { zeroed() };
    let sd_ptr: PSECURITY_DESCRIPTOR = (&mut sd as *mut SECURITY_DESCRIPTOR).cast();
    // SAFETY: `sd` is large enough for an absolute descriptor.
    check(unsafe { InitializeSecurityDescriptor(sd_ptr, SECURITY_DESCRIPTOR_REVISION) })?;
    // SAFETY: `new` stays alive until after SetKernelObjectSecurity.
    check(unsafe { SetSecurityDescriptorDacl(sd_ptr, 1, new.0.cast(), 0) })?;
    // Keep whether the folder inherits from its parent as it was.
    let keep = SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED;
    // SAFETY: valid descriptor.
    check(unsafe { SetSecurityDescriptorControl(sd_ptr, keep, control & keep) })?;
    // SAFETY: valid handle opened with WRITE_DAC and a valid descriptor.
    check(unsafe { SetKernelObjectSecurity(raw(handle), DACL_SECURITY_INFORMATION, sd_ptr) })
}

fn raw(h: &OwnedHandle) -> HANDLE {
    h.as_raw_handle()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        // SAFETY: reads the calling thread's last error.
        Err(io::Error::from_raw_os_error(
            unsafe { GetLastError() } as i32
        ))
    } else {
        Ok(())
    }
}

fn context(e: io::Error, path: &Path) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}
