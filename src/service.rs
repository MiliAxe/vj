use crate::config::{get_config_dir, Config};
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const SERVICE_NAME: &str = "vj-serve.service";

pub fn systemd_user_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("systemd").join("user");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".config")
        .join("systemd")
        .join("user")
}

pub fn unit_file_path() -> PathBuf {
    systemd_user_dir().join(SERVICE_NAME)
}

pub fn env_file_path() -> PathBuf {
    get_config_dir().join("service.env")
}

fn resolve_vj_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(canon) = fs::canonicalize(&exe) {
            return canon;
        }
        return exe;
    }
    which::which("vj").unwrap_or_else(|_| PathBuf::from("vj"))
}

fn quote_systemd_arg(s: &str) -> String {
    if s.chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\\')
    {
        let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{}\"", escaped)
    } else {
        s.to_string()
    }
}

pub fn render_unit_file(bin_path: &Path, port: u16, env_file: &Path) -> String {
    let bin = quote_systemd_arg(&bin_path.to_string_lossy());
    let env = quote_systemd_arg(&env_file.to_string_lossy());
    format!(
        "[Unit]\n\
         Description=vj Companion API & Mobile Inbox Server\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         EnvironmentFile=-{env}\n\
         ExecStart={bin} serve {port}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

pub fn write_env_file(path: &Path, token: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory {:?}", parent))?;
    }
    let content = format!("VJ_API_TOKEN={}\n", token.trim());
    fs::write(path, content).with_context(|| format!("Failed to write {:?}", path))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(path, perms)
            .with_context(|| format!("Failed to set 0600 permissions on {:?}", path))?;
    }

    Ok(())
}

fn ensure_systemctl() -> Result<()> {
    if which::which("systemctl").is_err() {
        bail!("systemctl not found in PATH. Systemd is required to manage the service.");
    }
    Ok(())
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    ensure_systemctl()?;
    let status = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .with_context(|| format!("Failed to execute systemctl --user {}", args.join(" ")))?;
    if !status.success() {
        bail!(
            "systemctl --user {} exited with status {}",
            args.join(" "),
            status
        );
    }
    Ok(())
}

pub fn print_unit(port_opt: Option<u16>, config: &Config) {
    let port = port_opt.unwrap_or(config.inbox_port);
    let bin = resolve_vj_binary();
    let env = env_file_path();
    print!("{}", render_unit_file(&bin, port, &env));
}

pub fn install_service(
    port_opt: Option<u16>,
    token_opt: Option<String>,
    no_enable: bool,
    config: &Config,
) -> Result<()> {
    ensure_systemctl()?;
    let port = port_opt.unwrap_or(config.inbox_port);
    let bin = resolve_vj_binary();
    let unit_dir = systemd_user_dir();
    let unit_path = unit_file_path();
    let env_path = env_file_path();

    fs::create_dir_all(&unit_dir)
        .with_context(|| format!("Failed to create systemd user dir {:?}", unit_dir))?;

    if let Some(tok) = token_opt.as_deref().filter(|s| !s.trim().is_empty()) {
        write_env_file(&env_path, tok)?;
        println!("[✓] Saved API token to {} (mode 0600)", env_path.display());
    }

    let unit_content = render_unit_file(&bin, port, &env_path);
    fs::write(&unit_path, unit_content)
        .with_context(|| format!("Failed to write unit file {:?}", unit_path))?;
    println!("[✓] Installed unit file: {}", unit_path.display());

    run_systemctl(&["daemon-reload"])?;

    if no_enable {
        println!("Service installed (not enabled). Start it with: vj service start");
    } else {
        run_systemctl(&["enable", "--now", SERVICE_NAME])?;
        println!("[✓] Enabled and started {} on port {}", SERVICE_NAME, port);
    }

    println!("Tip: run `loginctl enable-linger $USER` to keep vj serving before login.");
    Ok(())
}

pub fn uninstall_service() -> Result<()> {
    ensure_systemctl()?;
    let _ = run_systemctl(&["disable", "--now", SERVICE_NAME]);

    let unit_path = unit_file_path();
    if unit_path.exists() {
        fs::remove_file(&unit_path).with_context(|| format!("Failed to remove {:?}", unit_path))?;
        println!("[✓] Removed {}", unit_path.display());
    } else {
        println!("Unit file not found: {}", unit_path.display());
    }

    run_systemctl(&["daemon-reload"])?;
    println!("[✓] Uninstalled {}", SERVICE_NAME);
    Ok(())
}

pub fn start_service() -> Result<()> {
    run_systemctl(&["start", SERVICE_NAME])?;
    println!("[✓] Started {}", SERVICE_NAME);
    Ok(())
}

pub fn stop_service() -> Result<()> {
    run_systemctl(&["stop", SERVICE_NAME])?;
    println!("[✓] Stopped {}", SERVICE_NAME);
    Ok(())
}

pub fn restart_service() -> Result<()> {
    run_systemctl(&["restart", SERVICE_NAME])?;
    println!("[✓] Restarted {}", SERVICE_NAME);
    Ok(())
}

pub fn status_service() -> Result<()> {
    ensure_systemctl()?;
    let _ = Command::new("systemctl")
        .arg("--user")
        .arg("status")
        .arg("--no-pager")
        .arg(SERVICE_NAME)
        .status()
        .context("Failed to execute systemctl --user status")?;
    Ok(())
}

pub fn logs_service(follow: bool, lines: u32) -> Result<()> {
    if which::which("journalctl").is_err() {
        bail!("journalctl not found in PATH.");
    }
    let mut cmd = Command::new("journalctl");
    cmd.arg("--user")
        .arg("-u")
        .arg(SERVICE_NAME)
        .arg("-n")
        .arg(lines.to_string())
        .arg("--no-pager");
    if follow {
        cmd.arg("-f");
    }
    let _ = cmd.status().context("Failed to execute journalctl")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_unit_file_basic() {
        let unit = render_unit_file(
            Path::new("/home/mili/.local/bin/vj"),
            8080,
            Path::new("/home/mili/.config/vj/service.env"),
        );
        assert!(unit.contains("ExecStart=/home/mili/.local/bin/vj serve 8080"));
        assert!(unit.contains("EnvironmentFile=-/home/mili/.config/vj/service.env"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn test_render_unit_file_quotes_spaces() {
        let unit = render_unit_file(
            Path::new("/opt/my tools/vj"),
            9090,
            Path::new("/home/my user/.config/vj/service.env"),
        );
        assert!(unit.contains("ExecStart=\"/opt/my tools/vj\" serve 9090"));
        assert!(unit.contains("EnvironmentFile=-\"/home/my user/.config/vj/service.env\""));
    }

    #[test]
    fn test_write_env_file_and_permissions() {
        let dir = std::env::temp_dir().join(format!("vj_svc_test_{}", std::process::id()));
        let env_path = dir.join("service.env");
        write_env_file(&env_path, "  super-secret-token  ").unwrap();

        let content = fs::read_to_string(&env_path).unwrap();
        assert_eq!(content, "VJ_API_TOKEN=super-secret-token\n");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&env_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cli_parses_service_subcommands() {
        use crate::cli::{Cli, Commands, ServiceAction};
        use clap::Parser;

        let cli = Cli::try_parse_from([
            "vj",
            "service",
            "install",
            "--port",
            "9090",
            "--token",
            "abc",
            "--no-enable",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::Service {
                action:
                    ServiceAction::Install {
                        port,
                        token,
                        no_enable,
                    },
            }) => {
                assert_eq!(port, Some(9090));
                assert_eq!(token.as_deref(), Some("abc"));
                assert!(no_enable);
            }
            other => panic!("Unexpected command: {:?}", other),
        }

        let cli_logs = Cli::try_parse_from(["vj", "svc", "logs", "-f", "-n", "100"]).unwrap();
        match cli_logs.command {
            Some(Commands::Service {
                action: ServiceAction::Logs { follow, lines },
            }) => {
                assert!(follow);
                assert_eq!(lines, 100);
            }
            other => panic!("Unexpected command: {:?}", other),
        }
    }
}
