# Uses Frog the way a screen reader does: by the names of things, without the real mouse or keyboard.
# Usage: ui.ps1 -ProcessId N "<step>" ...   steps: press NAME | toggle NAME | wait MS | list
# NAME is a pattern such as "Close*". An open menu is looked at first.
param([Parameter(Mandatory, Position = 0, ValueFromRemainingArguments)][string[]]$Steps, [Parameter(Mandatory)][int]$ProcessId)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [Windows.Automation.AutomationElement]; $walk = [Windows.Automation.TreeWalker]::RawViewWalker
$mine = New-Object Windows.Automation.PropertyCondition($A::ProcessIdProperty, $ProcessId)
function Get-Below($e) { $c = $walk.GetFirstChild($e); while ($c) { $c; $c = $walk.GetNextSibling($c) } }
# Popups belong to their window, so they're below it.
function Get-Part {
  $rest = @()
  foreach ($w in $A::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $mine)) {
    foreach ($e in Get-Below $w) {
      if ($e.Current.ClassName -eq 'FrogPopup') { Get-Below $e } elseif ($e.Current.ClassName -notlike 'Chrome*' -and $e.Current.Name) { $rest += $e }
    }
  }
  $rest
}
function Get-Pattern($e, $kind) { $p = $null; if ($e.TryGetCurrentPattern($kind::Pattern, [ref]$p)) { $p } }
foreach ($s in $Steps) {
  $do, $name = $s -split ' ', 2
  if ($do -eq 'wait') { Start-Sleep -Milliseconds ([int]$name); continue }
  if ($do -eq 'list') { foreach ($e in Get-Part) { $c = $e.Current; "$($c.ControlType.ProgrammaticName -replace 'ControlType.', '') '$($c.Name)'$(if ($c.HasKeyboardFocus) { ' focused' })$(if ((Get-Pattern $e ([Windows.Automation.SelectionItemPattern])).Current.IsSelected) { ' selected' })" }; continue }
  $e = $null
  for ($i = 0; -not $e -and $i -lt 20; $i++) { $e = Get-Part | Where-Object { $_.Current.Name -like $name } | Select-Object -First 1; if (-not $e) { Start-Sleep -Milliseconds 100 } }
  if (-not $e) { "nothing called: $name"; continue }
  if ($do -eq 'toggle') { (Get-Pattern $e ([Windows.Automation.TogglePattern])).Toggle() } else { (Get-Pattern $e ([Windows.Automation.InvokePattern])).Invoke() }
  Start-Sleep -Milliseconds 250
}
