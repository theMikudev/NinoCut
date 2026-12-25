//! Detached process launch with no inherited handles.

use std::io;
use std::path::Path;

#[cfg(windows)]
pub fn spawn_detached(executable: &Path, arguments: &[String]) -> io::Result<()> {
    spawn_detached_with_env(executable, arguments, &[])
}

#[cfg(windows)]
pub fn spawn_detached_with_env(
    executable: &Path,
    arguments: &[String],
    environment: &[(&str, &str)],
) -> io::Result<()> {
    spawn_detached_with_env_pid(executable, arguments, environment).map(|_| ())
}

#[cfg(windows)]
pub fn spawn_detached_with_env_pid(
    executable: &Path,
    arguments: &[String],
    environment: &[(&str, &str)],
) -> io::Result<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        PROCESS_INFORMATION, STARTUPINFOW,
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

    let environment_block = if environment.is_empty() {
        Vec::new()
    } else {
        build_environment_block(environment)
    };
    let environment_pointer: *const std::ffi::c_void = if environment_block.is_empty() {
        std::ptr::null()
    } else {
        environment_block.as_ptr().cast()
    };
    let flags = CREATE_NO_WINDOW
        | CREATE_NEW_PROCESS_GROUP
        | if environment_pointer.is_null() {
            0
        } else {
            CREATE_UNICODE_ENVIRONMENT
        };

    // SAFETY: The Windows startup structures are zeroed and cb is set to
    // their real size. command_line and environment_block (when non-null) are
    // valid, null-terminated UTF-16 buffers that outlive the call. We ask
    // Windows not to inherit handles, and we close every handle returned in
    // PROCESS_INFORMATION before returning.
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
            flags,
            environment_pointer,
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
    Ok(process.dwProcessId)
}

#[cfg(windows)]
fn build_environment_block(environment: &[(&str, &str)]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    let mut entries: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    for (key, value) in environment {
        let lower = key.to_ascii_lowercase();
        entries.retain(|(existing, _)| {
            existing.to_string_lossy().to_ascii_lowercase() != lower
        });
        entries.push((
            std::ffi::OsString::from(key),
            std::ffi::OsString::from(value),
        ));
    }
    entries.sort_by(|left, right| {
        left.0
            .to_string_lossy()
            .to_ascii_lowercase()
            .cmp(&right.0.to_string_lossy().to_ascii_lowercase())
    });
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in entries {
        block.extend(key.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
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
    spawn_detached_with_env(executable, arguments, &[])
}

#[cfg(not(windows))]
pub fn spawn_detached_with_env(
    executable: &Path,
    arguments: &[String],
    environment: &[(&str, &str)],
) -> io::Result<()> {
    spawn_detached_with_env_pid(executable, arguments, environment).map(|_| ())
}

#[cfg(not(windows))]
pub fn spawn_detached_with_env_pid(
    executable: &Path,
    arguments: &[String],
    environment: &[(&str, &str)],
) -> io::Result<u32> {
    use std::process::{Command, Stdio};

    let mut command = Command::new(executable);
    command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (key, value) in environment {
        command.env(key, value);
    }
    command.spawn().map(|child| child.id())
}
