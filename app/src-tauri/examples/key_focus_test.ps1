$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$form = New-Object System.Windows.Forms.Form
$form.Text = 'CH9329 keyboard test'
$form.Size = New-Object System.Drawing.Size(460, 160)
$form.TopMost = $true
$box = New-Object System.Windows.Forms.TextBox
$box.Dock = 'Fill'
$form.Controls.Add($box)
$script:log = New-Object System.Collections.ArrayList
$form.add_KeyDown({ [void]$script:log.Add("form KeyDown: $($_.KeyCode)") })
$box.add_KeyDown({ [void]$script:log.Add("box KeyDown: $($_.KeyCode)") })
$form.Show()
$form.Activate()
[System.Windows.Forms.Application]::DoEvents()
$box.Focus()
[System.Windows.Forms.Application]::DoEvents()
Write-Host "active form: $([System.Windows.Forms.Form]::ActiveForm)"
Write-Host "active control: $($form.ActiveControl)"

$exe = (Resolve-Path (Join-Path $PSScriptRoot '..\target\debug\examples\ch9329_input.exe')).Path
& $exe keys a
for ($i = 0; $i -lt 24; $i++) {
  [System.Windows.Forms.Application]::DoEvents()
  Start-Sleep -Milliseconds 50
}
Write-Host "box text: [$($box.Text)]"
Write-Host 'key log:'
$script:log | Select-Object -First 10 | ForEach-Object { Write-Host "  $_" }
$form.Close()