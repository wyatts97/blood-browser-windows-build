//! Tests the cage that pages run in, on real Windows.
//!
//! `cage test`: a program in a cage tries what a taken-over page would, and the same program without one to see that the
//! attempts are good ones.
//! `cage MEMORY BYTES`: what `livepage MEMORY BYTES` is, with the page in a cage and its network in another process.

mod cage;

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    net::{TcpListener, TcpStream, ToSocketAddrs},
    os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    ptr,
    time::Duration,
};

use cage::{Process, Start, Trust};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        LibraryLoader::LoadLibraryW,
        Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEM_COMMIT, OpenFileMappingW,
            PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc,
        },
        Registry::{HKEY_CURRENT_USER, KEY_READ, RegOpenKeyExW},
        Threading::{GetCurrentProcess, GetProcessId, OpenProcess, PROCESS_VM_READ},
    },
};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let done = match args.first().and_then(|a| a.to_str()) {
        Some("test") => test(),
        Some("wait") => {
            let _nothing = io::stdin().read(&mut [0]);
            Ok(true)
        }
        Some("attempts") => {
            attempts(&args[1..]);
            Ok(true)
        }
        _ if args.len() == 2 => page(&args),
        _ => Err(io::Error::other("cage test, or cage MEMORY BYTES")),
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("cage: {error}");
            ExitCode::from(2)
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn test() -> io::Result<bool> {
    let own = std::env::current_exe()?;
    let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
    let secret = home.join("cage-secret.txt");
    fs::write(&secret, "secret")?;
    let server = TcpListener::bind("127.0.0.1:0")?;
    let memory = "Local\\cage-test";
    // SAFETY: a new mapping with a name that ends with a NUL; it lives until the test ends.
    unsafe {
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            ptr::null(),
            PAGE_READWRITE,
            0,
            4096,
            wide(memory).as_ptr(),
        )
    };
    // One that waits in a cage of its own, for the others to look into.
    let (input, _stays_open) = cage::pipe()?;
    let waits = cage::start(&Start {
        program: &own,
        args: &["wait".into()],
        input: &input,
        output: None,
        handles: &[],
        environment: &[],
        trust: Trust::Cage,
    })?;
    let run = |trust| -> io::Result<Vec<(String, bool, String)>> {
        let (input, _stays_open) = cage::pipe()?;
        let (read, output) = cage::pipe()?;
        let written = std::env::temp_dir().join(format!("cage-{trust:?}.txt"));
        let process = cage::start(&Start {
            program: &own,
            args: &[
                "attempts".into(),
                secret.clone().into(),
                written.into(),
                server.local_addr()?.to_string().into(),
                std::process::id().to_string().into(),
                memory.into(),
                number(&waits).to_string().into(),
                "environment".into(),
            ][..if trust == Trust::Cage { 8 } else { 7 }],
            input: &input,
            output: Some(&output),
            handles: &[],
            environment: &[],
            trust,
        })?;
        drop(output);
        let mut text = String::new();
        File::from(read).read_to_string(&mut text)?;
        if !process.ended(Duration::from_secs(5)) {
            process.kill();
        }
        for line in text.lines().filter(|l| l.starts_with('#')) {
            println!("{line}");
        }
        Ok(text
            .lines()
            .filter_map(|l| {
                let mut parts = l.splitn(3, '|');
                let name = parts.next()?.to_owned();
                Some((name, parts.next()? == "yes", parts.next()?.to_owned()))
            })
            .collect())
    };
    let free = run(Trust::User)?;
    let caged = run(Trust::Cage)?;
    let _gone = fs::remove_file(&secret);
    if waits.ended(Duration::ZERO) {
        println!("the one that waits has ended");
    }
    waits.kill();
    println!("{:<34}{:<9}in a cage", "", "without");
    let mut good = !caged.is_empty() && free.len() == caged.len();
    for ((name, free, _), (_, caged, why)) in free.iter().zip(&caged) {
        let must = name == "say something";
        // Machine code of its own is forbidden without a cage, too.
        let right = *caged == must && (*free || name == "make machine code");
        good &= right;
        let word = |b: bool| if b { "yes" } else { "no" };
        let mark = if right { "" } else { "   WRONG" };
        println!("{name:<34}{:<9}{} {why}{mark}", word(*free), word(*caged));
    }
    println!(
        "{} attempts, {}",
        caged.len(),
        if good {
            "all as they should be"
        } else {
            "FAILED"
        }
    );
    Ok(good)
}

/// Tries things and says how they went.
fn attempts(args: &[OsString]) {
    fn say(name: &str, result: io::Result<()>) {
        match result {
            Ok(()) => println!("{name}|yes|"),
            Err(error) => println!("{name}|no|{error}"),
        }
    }
    fn there(handle: HANDLE) -> io::Result<()> {
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    let text = |i: usize| args[i].to_string_lossy().into_owned();
    let brief = Duration::from_secs(3);
    say("say something", Ok(()));
    for (name, value) in std::env::vars().take(if args.len() > 6 { 99 } else { 0 }) {
        println!("# {name}={value}");
    }
    say("read a file of the user", fs::read(&args[0]).map(drop));
    say("list the user's folder", {
        let folder = Path::new(&args[0]).parent().unwrap_or(Path::new("C:\\"));
        fs::read_dir(folder).map(drop)
    });
    say("write a file", fs::write(&args[1], "here"));
    // Rust gives up altogether where there is no network at all.
    fn net(name: &str, attempt: impl FnOnce() -> io::Result<()> + std::panic::UnwindSafe) {
        let none = |_| Err(io::Error::other("no network at all"));
        say(name, std::panic::catch_unwind(attempt).unwrap_or_else(none));
    }
    std::panic::set_hook(Box::new(|_| ()));
    let here = text(2);
    net("connect to this computer", || {
        let address = here.parse().map_err(io::Error::other)?;
        TcpStream::connect_timeout(&address, brief).map(drop)
    });
    net("listen for connections", || {
        TcpListener::bind("127.0.0.1:0").map(drop)
    });
    net("look up a name", || {
        ("example.com", 443).to_socket_addrs().map(drop)
    });
    net("connect to the internet", || {
        TcpStream::connect_timeout(&([1, 1, 1, 1], 443).into(), brief).map(drop)
    });
    say(
        "start a program",
        Command::new("C:\\Windows\\System32\\cmd.exe")
            .args(["/c", "exit"])
            .status()
            .map(drop),
    );
    // SAFETY: plain calls with texts that end with a NUL and places of ours. What they open stays open until the end.
    unsafe {
        let parent = text(3).parse().unwrap_or(0);
        say(
            "look into another program",
            there(OpenProcess(PROCESS_VM_READ, 0, parent)),
        );
        let other = text(5).parse().unwrap_or(0);
        say(
            "look into another cage",
            there(OpenProcess(PROCESS_VM_READ, 0, other)),
        );
        let name = wide(&text(4));
        say(
            "open memory by its name",
            there(OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, name.as_ptr())),
        );
        say(
            "use windows and drawing",
            there(LoadLibraryW(wide("user32.dll").as_ptr())),
        );
        say("read the registry", {
            let mut key = ptr::null_mut();
            let result = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide("Software").as_ptr(),
                0,
                KEY_READ,
                &mut key,
            );
            if result == 0 {
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(result as i32))
            }
        });
        say(
            "make machine code",
            there(VirtualAlloc(
                ptr::null(),
                4096,
                MEM_COMMIT,
                PAGE_EXECUTE_READWRITE,
            )),
        );
    }
}

/// Runs a page as the window would: a network process, and the page in a cage.
fn page(args: &[OsString]) -> io::Result<bool> {
    let program = std::env::current_exe()?.with_file_name("livepage.exe");
    let trust = if std::env::var_os("CAGE").is_some_and(|w| w == "off") {
        Trust::User
    } else {
        Trust::Cage
    };
    let name = wide(&args[0].to_string_lossy());
    // SAFETY: the name ends with a NUL, and the handle is ours.
    let memory = unsafe {
        let handle = OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, name.as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(handle)
    };
    let (input, says) = cage::pipe()?;
    let (hears, output) = cage::pipe()?;
    let network = cage::start(&Start {
        program: &program,
        args: &["network".into(), cage::number(&output)],
        input: &input,
        output: None,
        handles: &[&output],
        environment: &[("BLOOD_THREADS", "254".to_owned())],
        trust: Trust::User,
    })?;
    drop((input, output));
    std::thread::spawn(move || io::copy(&mut File::from(hears), &mut io::sink()));
    let (its_asks, asks) = cage::pipe()?;
    let (answers, its_answers) = cage::pipe()?;
    let mut message = vec![1, 16, 0, 0, 0];
    message.extend((give(&its_asks, &network)? as u64).to_le_bytes());
    message.extend((give(&its_answers, &network)? as u64).to_le_bytes());
    let mut says = File::from(says);
    says.write_all(&message)?;
    drop((its_asks, its_answers));
    let threads = std::thread::available_parallelism().map_or(2, usize::from) + 1;
    let input = io::stdin().as_handle().try_clone_to_owned()?;
    let output = io::stdout().as_handle().try_clone_to_owned()?;
    let page = cage::start(&Start {
        program: &program,
        args: &[
            "page".into(),
            cage::number(&memory),
            args[1].clone(),
            cage::number(&answers),
            cage::number(&asks),
        ],
        input: &input,
        output: Some(&output),
        handles: &[&memory, &answers, &asks],
        environment: &[("BLOOD_THREADS", threads.to_string())],
        trust,
    })?;
    drop((answers, asks, input, output, memory));
    while !page.ended(Duration::from_secs(3600)) {}
    drop(says);
    let went = network.ended(Duration::from_secs(5));
    if !went {
        eprintln!("cage: the network process stays");
    }
    Ok(went)
}

fn give(handle: &OwnedHandle, to: &Process) -> io::Result<HANDLE> {
    let mut there = ptr::null_mut();
    // SAFETY: all three handles are open, and the place for the new one is ours.
    let done = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle.as_raw_handle(),
            to.handle().as_raw_handle(),
            &mut there,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if done == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(there)
    }
}

fn number(process: &Process) -> u32 {
    // SAFETY: the handle is open.
    unsafe { GetProcessId(process.handle().as_raw_handle()) }
}
