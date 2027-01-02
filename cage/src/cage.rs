//! Starts a program that gets exactly what it is given: the handles that are listed here, and with a `Cage` nothing else
//! of this computer. Written from Microsoft's documentation of `CreateProcessW`, `UpdateProcThreadAttribute` and
//! "AppContainer for legacy applications".

use std::{
    ffi::{OsStr, OsString, c_void},
    io,
    mem::size_of_val,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
    sync::{Mutex, OnceLock},
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, LocalFree, SetHandleInformation, WAIT_OBJECT_0},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName},
        PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
    },
    System::{
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_UI_RESTRICTIONS,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
        Pipes::CreatePipe,
        Threading::{
            CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            InitializeProcThreadAttributeList,
            PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
        WindowsProgramming::{
            PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT,
            PROCESS_CREATION_CHILD_PROCESS_RESTRICTED,
        },
    },
};

/// `PROCESS_CREATION_MITIGATION_POLICY_…_ALWAYS_ON`, each at its place among the four bits it has.
mod rule {
    pub const HEAP_TERMINATE: u64 = 1 << 12;
    pub const BOTTOM_UP_ASLR: u64 = 1 << 16;
    pub const HIGH_ENTROPY_ASLR: u64 = 1 << 20;
    pub const STRICT_HANDLES: u64 = 1 << 24;
    /// Nothing of windows and drawing, which is the largest part of the kernel that a program can reach.
    pub const NO_WIN32K: u64 = 1 << 28;
    pub const NO_EXTENSION_POINTS: u64 = 1 << 32;
    /// No machine code but what is in the program's own files.
    pub const NO_DYNAMIC_CODE: u64 = 1 << 36;
    pub const MICROSOFT_LIBRARIES_ONLY: u64 = 1 << 44;
    pub const SYSTEM_FONTS_ONLY: u64 = 1 << 48;
    pub const NO_REMOTE_LIBRARIES: u64 = 1 << 52;
    pub const NO_LOW_LIBRARIES: u64 = 1 << 56;
    pub const PREFER_SYSTEM32: u64 = 1 << 60;
}
const RULES: u64 = rule::HEAP_TERMINATE
    | rule::BOTTOM_UP_ASLR
    | rule::HIGH_ENTROPY_ASLR
    | rule::NO_EXTENSION_POINTS
    | rule::NO_DYNAMIC_CODE
    | rule::NO_REMOTE_LIBRARIES
    | rule::NO_LOW_LIBRARIES
    | rule::PREFER_SYSTEM32;
const CAGE_RULES: u64 = RULES
    | rule::STRICT_HANDLES
    | rule::NO_WIN32K
    | rule::MICROSOFT_LIBRARIES_ONLY
    | rule::SYSTEM_FONTS_ONLY;

/// How much a program may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    /// What its user may.
    User,
    /// Only to use what it was given. It opens no file, no connection, no other program and no window.
    Cage,
}

/// What a program starts with.
pub struct Start<'a> {
    pub program: &'a Path,
    pub args: &'a [OsString],
    pub input: &'a OwnedHandle,
    pub output: Option<&'a OwnedHandle>,
    /// Further handles. They have the same numbers there as here.
    pub handles: &'a [&'a OwnedHandle],
    /// What is added to the environment: all of this program's, or only what Windows needs in a cage.
    pub environment: &'a [(&'a str, String)],
    pub trust: Trust,
}

/// A program that was started. It ends with this one, however this one ends.
#[derive(Debug)]
pub struct Process(OwnedHandle);

impl Process {
    /// Whether it has ended, after waiting for that.
    pub fn ended(&self, patience: Duration) -> bool {
        let ms = u32::try_from(patience.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: the handle is valid as long as `self` is.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), ms) == WAIT_OBJECT_0 }
    }

    pub fn kill(&self) {
        // SAFETY: as above. It fails for one that has ended, which is as well.
        unsafe { TerminateProcess(self.0.as_raw_handle(), 1) };
    }

    pub fn handle(&self) -> &OwnedHandle {
        &self.0
    }
}

/// A pipe: where to read and where to write.
pub fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    const ROOM: u32 = 1 << 18;
    let (mut read, mut write): (HANDLE, HANDLE) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: both places are ours, and both handles are ours once the call succeeds.
    unsafe {
        yes(CreatePipe(&mut read, &mut write, ptr::null(), ROOM))?;
        Ok((
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        ))
    }
}

/// The number of a handle, for an argument.
pub fn number(handle: &OwnedHandle) -> OsString {
    (handle.as_raw_handle() as usize).to_string().into()
}

pub fn start(what: &Start) -> io::Result<Process> {
    let caged = what.trust == Trust::Cage;
    let mut line = quoted(what.program.as_os_str());
    for arg in what.args {
        line.push(u16::from(b' '));
        line.extend(quoted(arg));
    }
    line.push(0);
    let program = wide(what.program.as_os_str());
    let environment = environment(what.environment, caged);
    // A folder that even a cage may open.
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let folder = wide(Path::new(&system).join("System32").as_os_str());

    let mut given = vec![what.input.as_raw_handle()];
    given.extend(what.output.map(AsRawHandle::as_raw_handle));
    given.extend(what.handles.iter().map(|h| h.as_raw_handle()));
    let job = job(what.trust)?;
    let rules = if caged { CAGE_RULES } else { RULES };
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: if caged { name()? } else { ptr::null_mut() },
        ..Default::default()
    };
    let no_packages: u32 = PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT;
    let no_children: u32 = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;

    let mut list = Attributes::new(6)?;
    list.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, given.as_slice())?;
    list.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &job)?;
    list.set(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, &rules)?;
    if caged {
        list.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &capabilities)?;
        list.set(
            PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            &no_packages,
        )?;
        list.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &no_children)?;
    }

    let mut info = STARTUPINFOEXW::default();
    info.StartupInfo.cb = size_of_val(&info) as u32;
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    info.StartupInfo.hStdInput = what.input.as_raw_handle();
    info.StartupInfo.hStdOutput = what
        .output
        .map_or(ptr::null_mut(), AsRawHandle::as_raw_handle);
    info.lpAttributeList = list.place();
    // A console without a window is still a program of its own, which a cage can't have. Without a cage, programs that
    // this one starts would open a window if there were none.
    let console = if caged {
        DETACHED_PROCESS
    } else {
        CREATE_NO_WINDOW
    };

    let guard = caged.then(Guard::new).transpose()?;
    let guard = guard.as_ref().map(|g| g.attributes());
    let guarded = guard.as_ref().map_or(ptr::null(), ptr::from_ref);

    // One at a time: what may be inherited is a mark on the handle, for all programs that start meanwhile.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let _marked = Marked::new(&given)?;
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: every pointer is to something above that lives until the end of this function, the texts end with a NUL,
    // and the command line may be written to. Both handles are ours once the call succeeds.
    unsafe {
        yes(CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            guarded,
            guarded,
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | console,
            environment.as_ptr().cast(),
            folder.as_ptr(),
            (&raw const info).cast(),
            &mut process,
        ))?;
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok(Process(OwnedHandle::from_raw_handle(process.hProcess)))
    }
}

/// Marks handles as such that a program may inherit, for as long as this lives.
struct Marked<'a>(&'a [HANDLE]);

impl<'a> Marked<'a> {
    fn new(handles: &'a [HANDLE]) -> io::Result<Self> {
        let marked = Self(handles);
        for &handle in handles {
            // SAFETY: the handles are borrowed by `start`, so they are open.
            yes(unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
        }
        Ok(marked)
    }
}

impl Drop for Marked<'_> {
    fn drop(&mut self) {
        for &handle in self.0 {
            // SAFETY: as above.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// The identity of all cages. Windows wants to know it before a program starts with it, and keeps a folder for it, which
/// stays empty. The installer's other half takes it away.
struct Name(PSID);

// SAFETY: it is never changed or freed.
unsafe impl Send for Name {}
// SAFETY: as above.
unsafe impl Sync for Name {}

const NAME: &str = "livepage.cage";

fn name() -> io::Result<PSID> {
    static KNOWN: OnceLock<Name> = OnceLock::new();
    if let Some(name) = KNOWN.get() {
        return Ok(name.0);
    }
    let text = wide(OsStr::new(NAME));
    let mut sid: PSID = ptr::null_mut();
    // SAFETY: the texts end with a NUL, and the place for the result is ours.
    let result = unsafe {
        let all = text.as_ptr();
        let new = CreateAppContainerProfile(all, all, all, ptr::null(), 0, &mut sid);
        if new == EXISTS {
            DeriveAppContainerSidFromAppContainerName(all, &mut sid)
        } else {
            new
        }
    };
    if result < 0 || sid.is_null() {
        // The lower half of most of these is an ordinary error of Windows.
        return Err(io::Error::from_raw_os_error(result & 0xFFFF));
    }
    Ok(KNOWN.get_or_init(|| Name(sid)).0)
}
/// `HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS)`
const EXISTS: i32 = 0x8007_00B7_u32 as i32;

/// Who may open a program in a cage: its user and the system. That leaves out the other cages, though they have the same
/// user and the same name.
struct Guard(PSECURITY_DESCRIPTOR);

impl Guard {
    fn new() -> io::Result<Self> {
        let rules = wide(OsStr::new("D:P(A;;GA;;;OW)(A;;GA;;;SY)"));
        let mut guard: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the text ends with a NUL, and the place for the result is ours.
        yes(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rules.as_ptr(),
                SDDL_REVISION_1,
                &mut guard,
                ptr::null_mut(),
            )
        })?;
        Ok(Self(guard))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: it came from the call above, which asks for this.
        unsafe { LocalFree(self.0) };
    }
}

/// Further properties of a program that starts.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: without a place for the list, this only says how large it is.
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &mut size) };
        let mut place = vec![0usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: the place is as large as was asked for.
        yes(unsafe {
            InitializeProcThreadAttributeList(place.as_mut_ptr().cast(), count, 0, &mut size)
        })?;
        Ok(Self(place))
    }

    /// `value` must live as long as the list is used.
    fn set<T: ?Sized>(&mut self, what: u32, value: &T) -> io::Result<()> {
        // SAFETY: the list is valid and has room, and the value is as large as is said.
        yes(unsafe {
            UpdateProcThreadAttribute(
                self.place(),
                0,
                what as usize,
                ptr::from_ref(value).cast::<c_void>(),
                size_of_val(value),
                ptr::null_mut(),
                ptr::null(),
            )
        })
    }

    fn place(&mut self) -> *mut c_void {
        self.0.as_mut_ptr().cast()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: `new` made the list.
        unsafe { DeleteProcThreadAttributeList(self.place()) };
    }
}

/// Every `JOB_OBJECT_UILIMIT_…` that all versions know. The newest has one more, for input methods.
const NO_DESKTOP: u32 = 0xFF;

/// The job that Windows ends with this program, however that ends. Those in cages also have no part in the desktop.
fn job(trust: Trust) -> io::Result<HANDLE> {
    static JOBS: [OnceLock<usize>; 2] = [OnceLock::new(), OnceLock::new()];
    let place = &JOBS[usize::from(trust == Trust::Cage)];
    if let Some(&job) = place.get() {
        return Ok(job as HANDLE);
    }
    // SAFETY: a new job without a name; each information is the size it says. The job is never closed on purpose, so it
    // closes when this program ends.
    let job = unsafe {
        let job = CreateJobObjectW(ptr::null(), ptr::null());
        yes(i32::from(!job.is_null()))?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        yes(SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ))?;
        if trust == Trust::Cage {
            let screen = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: NO_DESKTOP,
            };
            yes(SetInformationJobObject(
                job,
                JobObjectBasicUIRestrictions,
                (&raw const screen).cast(),
                size_of_val(&screen) as u32,
            ))?;
        }
        job as usize
    };
    // Should two threads come here at once, the job of the slower one stays empty.
    Ok(*place.get_or_init(|| job) as HANDLE)
}

fn environment(more: &[(&str, String)], caged: bool) -> Vec<u16> {
    let mut all: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| {
            let needed = ["SystemRoot", "SystemDrive", "windir"];
            !caged || needed.iter().any(|n| name.eq_ignore_ascii_case(n))
        })
        .filter(|(name, _)| !more.iter().any(|(n, _)| name.eq_ignore_ascii_case(n)))
        .collect();
    all.extend(more.iter().map(|(n, v)| (n.into(), v.into())));
    if caged {
        // Windows wants to put the cage's own folder into this one, and fails without it.
        all.push(("LOCALAPPDATA".into(), "C:\\".into()));
    }
    // Windows wants them in this order.
    all.sort_by_key(|(name, _)| name.to_ascii_uppercase());
    let mut block = Vec::new();
    for (name, value) in all {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// An argument as `CommandLineToArgvW` takes it apart: backslashes count only before a quote.
fn quoted(arg: &OsStr) -> Vec<u16> {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let mut out = vec![QUOTE];
    let mut backslashes = 0;
    for unit in arg.encode_wide() {
        if unit == QUOTE {
            out.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
        }
        backslashes = if unit == BACKSLASH {
            backslashes + 1
        } else {
            0
        };
        out.push(unit);
    }
    out.extend(std::iter::repeat_n(BACKSLASH, backslashes));
    out.push(QUOTE);
    out
}

fn yes(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
