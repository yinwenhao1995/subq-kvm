$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$exe = (Resolve-Path (Join-Path $PSScriptRoot '..\target\debug\examples\ch9329_input.exe')).Path
$script:typed = ''

$form = New-Object System.Windows.Forms.Form
$form.Text = 'usb-kvm CH9329 input test'
$form.Size = New-Object System.Drawing.Size(480, 160)
$form.StartPosition = 'CenterScreen'
$box = New-Object System.Windows.Forms.TextBox
$box.Multiline = $true
$box.Dock = 'Fill'
$form.Controls.Add($box)

$typeTimer = New-Object System.Windows.Forms.Timer
$typeTimer.Interval = 700
$typeTimer.add_Tick({
    $typeTimer.Stop()
    & $exe keys kvm
})
$readTimer = New-Object System.Windows.Forms.Timer
$readTimer.Interval = 2600
$readTimer.add_Tick({
    $readTimer.Stop()
    $script:typed = $box.Text
    $form.Close()
})
$form.add_Shown({
    $box.Focus()
    $typeTimer.Start()
    $readTimer.Start()
})
$form.ShowDialog() | Out-Null
Write-Host "textbox contains: [$script:typed]"

$before = [System.Windows.Forms.Cursor]::Position
& $exe mouse 10 10
Start-Sleep -Milliseconds 300
$after = [System.Windows.Forms.Cursor]::Position
& $exe mouse -10 -10
Start-Sleep -Milliseconds 200
$restored = [System.Windows.Forms.Cursor]::Position
Write-Host "cursor: before=$before after=$after restored=$restored"

$okKeys = ($script:typed -eq 'kvm')
$okMouse = ($after.X -ne $before.X -or $after.Y -ne $before.Y)
Write-Host "RESULT keys=$okKeys mouse=$okMouse"
if (-not $okKeys) { exit 1 }