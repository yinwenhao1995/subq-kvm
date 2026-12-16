//! WinRM 代码通道：在本机通过 PowerShell 远程执行被控机命令。

use std::process::Command;

/// 生成在被控机上执行命令的 PowerShell 脚本。
///
/// 主机名做单引号转义；用户名和密码从子进程环境变量读取，不出现在命令行或脚本里。
pub fn winrm_script(host: &str, command: &str) -> String {
    let host = host.replace('\'', "''");
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $secure = ConvertTo-SecureString -String $env:WINRM_PASSWORD -AsPlainText -Force\n\
         $cred = New-Object System.Management.Automation.PSCredential($env:WINRM_USER, $secure)\n\
         Invoke-Command -ComputerName '{host}' -Credential $cred -ScriptBlock {{ {command} }}"
    )
}

/// 通过 WinRM 在被控机上执行一段 PowerShell，返回输出。
///
/// 需要被控机开启 WinRM（Windows 自带，管理员执行 Enable-PSRemoting -Force）。
pub fn run(host: &str, user: &str, password: &str, command: &str) -> Result<String, String> {
    let script = winrm_script(host, command);
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .env("WINRM_USER", user)
        .env("WINRM_PASSWORD", password)
        .output()
        .map_err(|error| format!("无法启动 PowerShell: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(stdout)
    } else {
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_reads_credentials_from_env() {
        let script = winrm_script("192.168.50.2", "Get-Process");
        assert!(script.contains("$env:WINRM_PASSWORD"), "密码不能写进脚本");
        assert!(script.contains("$env:WINRM_USER"));
        assert!(script.contains("Invoke-Command"));
        assert!(script.contains("-ComputerName '192.168.50.2'"));
        assert!(script.contains("Get-Process"));
    }

    #[test]
    fn host_is_quoted_safely() {
        let script = winrm_script("h'; Remove-Item C:\\ -Recurse; '", "whoami");
        assert!(script.contains("h''; Remove-Item"), "单引号应被转义: {script}");
    }
}