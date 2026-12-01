//! 开机自启：写入/删除 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 单元测试只覆盖命令行拼接，不触碰真实注册表；注册表操作在启动时与用户
//! 切换开关时执行，失败会回传给调用方展示。

use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

use super::win_util::wide;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "BubbleTool";

/// 出现在启动项里的命令行：可执行文件路径必须带引号，防止空格被拆成参数。
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// 开启或关闭开机自启。`enabled = true` 时写入当前 exe 路径。
pub fn apply(enabled: bool, exe: &Path) -> Result<(), String> {
    if enabled {
        write_command(&run_command(exe))
    } else {
        remove_command()
    }
}

fn write_command(command: &str) -> Result<(), String> {
    let key_path = wide(RUN_KEY);
    let value_name = wide(RUN_VALUE);
    let value = wide(command);
    let value_bytes =
        unsafe { std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), value.len() * 2) };
    unsafe {
        let mut key = HKEY::default();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_path.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        );
        if status.0 != 0 {
            return Err(format!("打开 HKCU\\Run 失败：{}", status.0));
        }
        let status = RegSetValueExW(
            key,
            PCWSTR(value_name.as_ptr()),
            0,
            REG_SZ,
            Some(value_bytes),
        );
        let _ = RegCloseKey(key);
        if status.0 != 0 {
            return Err(format!("写入开机自启失败：{}", status.0));
        }
    }
    Ok(())
}

fn remove_command() -> Result<(), String> {
    let key_path = wide(RUN_KEY);
    let value_name = wide(RUN_VALUE);
    unsafe {
        let mut key = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_path.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut key,
        );
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status.0 != 0 {
            return Err(format!("打开 HKCU\\Run 失败：{}", status.0));
        }
        let status = RegDeleteValueW(key, PCWSTR(value_name.as_ptr()));
        let _ = RegCloseKey(key);
        if status.0 != 0 && status != ERROR_FILE_NOT_FOUND {
            return Err(format!("删除开机自启失败：{}", status.0));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn run_key_and_value_are_stable() {
        assert_eq!(RUN_KEY, r"Software\Microsoft\Windows\CurrentVersion\Run");
        assert_eq!(RUN_VALUE, "BubbleTool");
    }

    #[test]
    fn run_command_quotes_exe_path_with_spaces() {
        let exe = Path::new(r"C:\Program Files\BubbleTool\BubbleTool.exe");
        assert_eq!(
            run_command(exe),
            r#""C:\Program Files\BubbleTool\BubbleTool.exe""#
        );
    }

    #[test]
    fn run_command_quotes_paths_without_spaces() {
        let exe = Path::new(r"C:\BubbleTool\BubbleTool.exe");
        assert_eq!(run_command(exe), r#""C:\BubbleTool\BubbleTool.exe""#);
    }

    #[test]
    fn run_command_preserves_unicode_paths() {
        let exe = Path::new(r"D:\工具\气泡工具\BubbleTool.exe");
        assert_eq!(run_command(exe), r#""D:\工具\气泡工具\BubbleTool.exe""#);
    }
}
