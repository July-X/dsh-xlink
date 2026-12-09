param(
  [Parameter(Mandatory)][string]$Run,
  [Parameter(Mandatory)][string]$Authentication,
  [Parameter(Mandatory)][string]$Configuration,
  [Parameter(Mandatory)][string]$Prompt
)
$ErrorActionPreference = 'Stop'
$repo = Join-Path $Run 'repo'
$profileDir = (Resolve-Path (Join-Path $Run 'profile')).Path
$env:CODEX_HOME = $profileDir; $env:HOME = $profileDir; $env:USERPROFILE = $profileDir
Copy-Item -LiteralPath $Configuration -Destination $profileDir
$authCopy = Join-Path $profileDir 'auth.json'
Copy-Item -LiteralPath $Authentication -Destination $authCopy
try {
  $PSNativeCommandUseErrorActionPreference = $false
  '' | codex exec --ignore-rules --json -m gpt-6.2-sol `
    -c 'windows.sandbox="unelevated"' -c 'approval_policy="never"' -c 'project_doc_max_bytes=262144' `
    -s workspace-write -C $repo $Prompt 1> (Join-Path $Run 'events.jsonl') 2> (Join-Path $Run 'stderr.txt')
  $exit = $LASTEXITCODE
  $exit | Set-Content (Join-Path $Run 'exit.txt')
  "$(Split-Path $Run -Leaf): exit $exit"
} finally {
  if (Test-Path -LiteralPath $authCopy) { Remove-Item -LiteralPath $authCopy -Force }
}
