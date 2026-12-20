//! Windows host provisioning is a separate, local CLI action. The JSON Lines
//! server deliberately has no operation that installs a service or elevates.
use crate::protocol::Result;
use std::net::IpAddr;

#[derive(PartialEq, Debug)]
enum Action {
    Status,
    Enable(Option<IpAddr>),
}

fn parse(args: &[String]) -> Result<Action> {
    match args {
        [cmd] if cmd == "status" => Ok(Action::Status),
        [cmd] if cmd == "enable" => Ok(Action::Enable(None)),
        [cmd, flag, ip] if cmd == "enable" && flag == "--allow-from" => {
            let ip = ip.parse::<IpAddr>().map_err(|_| "invalid_client_address")?;
            if ip.is_unspecified() || ip.is_multicast() {
                return Err("invalid_client_address");
            }
            Ok(Action::Enable(Some(ip)))
        }
        _ => Err("usage: pagacode ssh status | enable [--allow-from IP]"),
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let action = parse(args)?;
    #[cfg(windows)]
    {
        execute(action)
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Err("windows_only")
    }
}

#[cfg(windows)]
fn execute(action: Action) -> Result<()> {
    use std::os::windows::ffi::OsStringExt;
    use std::{
        env,
        ffi::OsString,
        path::PathBuf,
        process::{Command, Stdio},
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    if matches!(action, Action::Enable(_))
        && ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
            .iter()
            .any(|key| env::var_os(key).is_some())
    {
        return Err("enable_from_a_local_windows_session");
    }
    let mut buf = [0u16; 1024];
    // SAFETY: the size passed to the Windows API is the allocated WCHAR count.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("system_directory_unavailable");
    }
    let system = PathBuf::from(OsString::from_wide(&buf[..len]));
    let exe = env::current_exe().map_err(|_| "executable_unavailable")?;
    let mut ps = Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"));
    ps.current_dir(&system)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("windows_ssh.ps1"),
        ])
        .env("PAGACODE_SSH_EXE", exe)
        .env(
            "PAGACODE_SSH_MODE",
            if action == Action::Status {
                "status"
            } else {
                "enable"
            },
        )
        .env(
            "PAGACODE_SSH_ADDRESS",
            match action {
                Action::Enable(Some(ip)) => ip.to_string(),
                _ => "LocalSubnet".to_owned(),
            },
        )
        .stdin(Stdio::null());
    let code = ps
        .status()
        .map_err(|_| "windows_powershell_unavailable")?
        .code();
    match code {
        Some(0) => {
            if action != Action::Status {
                println!(
                    "OpenSSH Server is running. Existing login policies still apply. Check the SSH user's PATH for pagacode.exe."
                );
            }
            Ok(())
        }
        Some(n @ 2..=6) => Err(ERRORS[(n - 2) as usize]),
        _ => Err("windows_ssh_setup_failed"),
    }
}

const ERRORS: [&str; 5] = [
    "administrator_approval_required",
    "restart_windows_then_repeat_ssh_enable",
    "openssh_feature_unavailable_check_windows_update_or_contact_administrator",
    "firewall_policy_requires_administrator_review",
    "sshd_start_failed_check_windows_event_log",
];

// Preserve the diagnosis across the UAC boundary even when the elevated
// console closes before the original caller can read its output.
pub fn exit_code(error: &str) -> std::process::ExitCode {
    ERRORS
        .iter()
        .position(|s| *s == error)
        .map_or(std::process::ExitCode::FAILURE, |n| {
            std::process::ExitCode::from(n as u8 + 2)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_only_fixed_actions_and_single_addresses() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(parse(&args("status")).unwrap(), Action::Status);
        assert_eq!(parse(&args("enable")).unwrap(), Action::Enable(None));
        for ip in ["192.0.2.5", "2001:db8::1"] {
            assert!(parse(&args(&format!("enable --allow-from {ip}"))).is_ok());
        }
        for bad in [
            "",
            "install",
            "enable --force",
            "enable --allow-from Any",
            "enable --allow-from 0.0.0.0/0",
            "enable --allow-from 1.2.3.4;foo",
            "status enable",
        ] {
            assert!(parse(&args(bad)).is_err());
        }
    }
}
