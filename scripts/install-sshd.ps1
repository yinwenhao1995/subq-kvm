# 安装并启用 OpenSSH Server（需要管理员 PowerShell）
# 用法: powershell -ExecutionPolicy Bypass -File scripts\install-sshd.ps1
$ErrorActionPreference = 'Stop'

# 允许访问 SSH 的网段：直连网线默认 192.168.50.0/24
$allowedSubnet = '192.168.50.0/24'

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { throw '请在管理员 PowerShell 中运行这个脚本' }

# 1. 安装 OpenSSH Server 可选组件
$capability = Get-WindowsCapability -Online -Name 'OpenSSH.Server*' | Select-Object -First 1
if ($capability.State -ne 'Installed') {
    Write-Host "安装 $($capability.Name) ..."
    Add-WindowsCapability -Online -Name $capability.Name | Out-Null
} else {
    Write-Host 'OpenSSH Server 已安装'
}

# 2. 服务开机自启并启动
Set-Service -Name sshd -StartupType Automatic
Start-Service sshd

# 3. 只允许公钥登录（禁用密码），并保留管理员密钥目录的默认配置
$config = 'C:\ProgramData\ssh\sshd_config'
$text = Get-Content -Raw $config
if ($text -notmatch '(?m)^\s*PasswordAuthentication\s+no') {
    Add-Content -Path $config -Value "`n# usb-kvm: 只允许公钥登录`nPasswordAuthentication no"
}

# 4. 防火墙只对直连网线段放行 22 端口
$ruleName = 'usb-kvm SSH direct link'
Get-NetFirewallRule -Name $ruleName -ErrorAction SilentlyContinue | Remove-NetFirewallRule
New-NetFirewallRule -Name $ruleName -DisplayName $ruleName -Enabled True -Direction Inbound -Protocol TCP -LocalPort 22 -RemoteAddress $allowedSubnet -Action Allow | Out-Null

# 5. 重启服务让配置生效
Restart-Service sshd
Get-Service sshd | Select-Object Name, Status, StartType | Format-Table -AutoSize
Write-Host '完成。把公钥放到 C:\Users\<用户>\.ssh\authorized_keys 即可登录。'