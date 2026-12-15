//! Detached process launch with no inherited handles.

use std::io;
use std::path::Path;

#[cfg(windows)]
pub fn spawn_detached(executable: &Path, arguments: &[String]) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION,
        STARTUPINFOW,
    };

    let mut command_line = String::new();
    command_line.push('"');
    command_line.push_str(&executable.to_string_lossy());
    command_line.push('"');
    for argument in arguments {
        command_line.push(' ');
        command_line.push_str(&quote_argument(argument));
    }
    let mut command_line: Vec<u16> = std::ffi::OsStr::new(&command_line)
        .encode_wide()
        .chain(Some(0))
        .collect();

    // SAFETY: The Windows startup structures are zeroed and `cb` is set to
    // their real size. `command_line` is a valid, null-terminated UTF-16
    // buffer. We ask Windows not to inherit handles, and we close every handle
    // returned in PROCESS_INFORMATION before returning.
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = u32::try_from(std::mem::size_of::<STARTUPINFOW>())
        .map_err(|_| io::Error::other("STARTUPINFOW is too large"))?;
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    let created = unsafe {
        CreateProcessW(
            std::ptr::null(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
            std::ptr::null(),
            std::ptr::null(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: Both handles are owned by this call and are valid because
    // CreateProcessW succeeded. Closing them does not terminate the process.
    unsafe {
        CloseHandle(process.hProcess);
        CloseHandle(process.hThread);
    }
    Ok(())
}

#[cfg(windows)]
fn quote_argument(argument: &str) -> String {
    if !argument.is_empty()
        && !argument
            .chars()
            .any(|character| character.is_whitespace() || character == '"')
    {
        return argument.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                quoted.push(character);
                backslashes = 0;
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(not(windows))]
pub fn spawn_detached(executable: &Path, arguments: &[String]) -> io::Result<()> {
    use std::process::{Command, Stdio};

    Command::new(executable)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}