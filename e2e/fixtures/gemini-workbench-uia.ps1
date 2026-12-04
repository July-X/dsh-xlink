param(
  [Parameter(Mandatory=$true)][string]$Binary,
  [ValidateSet('find','read','click','expand','select')][string]$Action,
  [Parameter(Mandatory=$true)][string]$Name
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$apps = @(Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($Binary)) -ErrorAction SilentlyContinue |
  Where-Object { $_.Path -eq $Binary })
if ($apps.Count -ne 1) { throw 'Expected exactly one isolated application process' }

$a = [Windows.Automation.AutomationElement]
$scope = [Windows.Automation.TreeScope]
$process = [Windows.Automation.PropertyCondition]::new($a::ProcessIdProperty, [int]$apps[0].Id)
$windows = $a::RootElement.FindAll($scope::Children, $process)
if ($Action -eq 'select') {
  $condition = [Windows.Automation.PropertyCondition]::new($a::ControlTypeProperty, [Windows.Automation.ControlType]::TreeItem)
} else {
  $condition = [Windows.Automation.PropertyCondition]::new($a::NameProperty, $Name)
}
$elements = @($windows | ForEach-Object { $_.FindAll($scope::Descendants, $condition) } |
  Where-Object { -not $_.Current.IsOffscreen -and ($Action -ne 'select' -or $_.Current.Name.Contains($Name)) })
if ($Action -eq 'find') {
  ConvertTo-Json -InputObject ($elements.Count -gt 0) -Compress
  exit
}
if ($Action -eq 'read') {
  $all = [Windows.Automation.Condition]::TrueCondition
  $names = @($elements | ForEach-Object { $_.FindAll($scope::Descendants, $all) } |
    ForEach-Object { $_.Current.Name } | Where-Object { $_ })
  ConvertTo-Json -InputObject $names -Compress
  exit
}

$targets = @($elements | Where-Object {
  $_.Current.IsEnabled -and
  $_.Current.ControlType.ProgrammaticName -in 'ControlType.Button','ControlType.TreeItem','ControlType.Hyperlink'
})
if ($targets.Count -ne 1) { 'false'; exit }
$element = $targets[0]
$pattern = $null
if ($Action -eq 'expand') {
  if (-not $element.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pattern)) { 'false'; exit }
  if ($pattern.Current.ExpandCollapseState -eq [Windows.Automation.ExpandCollapseState]::Collapsed) {
    $pattern.Expand()
    'false'
    exit
  }
} elseif ($element.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
  $pattern.Invoke()
} elseif ($element.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
  $pattern.Select()
} else {
  'false'
  exit
}
'true'
