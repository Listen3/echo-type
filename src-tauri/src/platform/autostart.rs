use anyhow::Result;
use std::path::Path;

pub const AUTOSTART_ARG: &str = "--autostart";

pub fn format_autostart_command(exe_path: &Path) -> String {
    format!("\"{}\" {}", exe_path.display(), AUTOSTART_ARG)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::format_autostart_command;
    use anyhow::{anyhow, Context, Result};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
    };

    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE_NAME: &str = "EchoType";

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn is_autostart_enabled() -> Result<bool> {
        let subkey = to_wide(RUN_SUBKEY);
        let val_name = to_wide(VALUE_NAME);
        let mut hkey = HKEY::default();

        let open_err = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if open_err == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if open_err != ERROR_SUCCESS {
            return Err(anyhow!(
                "Failed to open Windows Run registry key (code {})",
                open_err.0
            ));
        }

        let mut val_type = REG_VALUE_TYPE::default();
        let mut data_len: u32 = 0;
        let query_err = unsafe {
            let res = RegQueryValueExW(
                hkey,
                PCWSTR(val_name.as_ptr()),
                None,
                Some(&mut val_type),
                None,
                Some(&mut data_len),
            );
            let _ = RegCloseKey(hkey);
            res
        };

        if query_err == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if query_err != ERROR_SUCCESS {
            return Err(anyhow!(
                "Failed to query Windows Run registry value (code {})",
                query_err.0
            ));
        }

        Ok(val_type == REG_SZ && data_len > 2)
    }

    pub fn set_autostart_enabled(enabled: bool) -> Result<bool> {
        let subkey = to_wide(RUN_SUBKEY);
        let val_name = to_wide(VALUE_NAME);
        let mut hkey = HKEY::default();

        let open_err = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if open_err != ERROR_SUCCESS {
            return Err(anyhow!(
                "Failed to open Windows Run registry key for writing (code {})",
                open_err.0
            ));
        }

        let op_res: Result<()> = if enabled {
            let exe = std::env::current_exe().context("Failed to locate EchoType executable")?;
            let cmd = format_autostart_command(&exe);
            let wide = to_wide(&cmd);
            let bytes: Vec<u8> = wide.iter().flat_map(|w| w.to_le_bytes()).collect();
            let set_err = unsafe {
                RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(&bytes))
            };
            if set_err != ERROR_SUCCESS {
                Err(anyhow!(
                    "Failed to write Windows Run registry value (code {})",
                    set_err.0
                ))
            } else {
                Ok(())
            }
        } else {
            let del_err = unsafe { RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr())) };
            if del_err != ERROR_SUCCESS && del_err != ERROR_FILE_NOT_FOUND {
                Err(anyhow!(
                    "Failed to remove Windows Run registry value (code {})",
                    del_err.0
                ))
            } else {
                Ok(())
            }
        };

        unsafe {
            let _ = RegCloseKey(hkey);
        }

        op_res?;
        Ok(enabled)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::AUTOSTART_ARG;
    use crate::platform::BUNDLE_IDENTIFIER;
    use anyhow::{Context, Result};
    use std::fs;
    use std::path::PathBuf;

    const LEGACY_PLIST: &str = "com.echotype.app.plist";

    fn launch_agents_dir() -> Result<PathBuf> {
        let home = std::env::var_os("HOME").context("HOME environment variable not set")?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents"))
    }

    pub fn is_autostart_enabled() -> Result<bool> {
        let directory = launch_agents_dir()?;
        Ok(directory.join(format!("{BUNDLE_IDENTIFIER}.plist")).exists()
            || directory.join(LEGACY_PLIST).exists())
    }

    pub fn set_autostart_enabled(enabled: bool) -> Result<bool> {
        let directory = launch_agents_dir()?;
        let path = directory.join(format!("{BUNDLE_IDENTIFIER}.plist"));
        if enabled {
            fs::create_dir_all(&directory)?;
            let exe = std::env::current_exe().context("Failed to locate EchoType executable")?;
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{BUNDLE_IDENTIFIER}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>{}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
</dict>
</plist>
"#,
                exe.display(),
                AUTOSTART_ARG
            );
            fs::write(&path, plist)?;
        } else {
            remove_plist(&path)?;
        }
        remove_plist(&directory.join(LEGACY_PLIST))?;
        Ok(enabled)
    }

    fn remove_plist(path: &std::path::Path) -> Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::format_autostart_command;
    use anyhow::{Context, Result};
    use std::fs;
    use std::path::PathBuf;

    fn desktop_path() -> Result<PathBuf> {
        let config_dir = match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => {
                let home = std::env::var_os("HOME").context("HOME environment variable not set")?;
                PathBuf::from(home).join(".config")
            }
        };
        Ok(config_dir.join("autostart").join("echotype.desktop"))
    }

    pub fn is_autostart_enabled() -> Result<bool> {
        Ok(desktop_path()?.exists())
    }

    pub fn set_autostart_enabled(enabled: bool) -> Result<bool> {
        let path = desktop_path()?;
        if enabled {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let exe = std::env::current_exe().context("Failed to locate EchoType executable")?;
            let desktop = format!(
                "[Desktop Entry]\nType=Application\nName=EchoType\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
                format_autostart_command(&exe)
            );
            fs::write(&path, desktop)?;
        } else if path.exists() {
            fs::remove_file(&path)?;
        }
        Ok(enabled)
    }
}

pub fn is_autostart_enabled() -> Result<bool> {
    imp::is_autostart_enabled()
}

pub fn set_autostart_enabled(enabled: bool) -> Result<bool> {
    imp::set_autostart_enabled(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_autostart_command_with_quotes_and_flag() {
        let cmd = format_autostart_command(Path::new(r"C:\Program Files\EchoType\echotype.exe"));
        assert_eq!(cmd, r#""C:\Program Files\EchoType\echotype.exe" --autostart"#);
    }
}
