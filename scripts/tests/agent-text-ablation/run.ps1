param([Parameter(Mandatory)][string]$Output, [Parameter(Mandatory)][string]$Authentication)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$revision = '450496fb2f9cee3a4583d8f3c207f53275480450'
$originalAuth = (Resolve-Path -LiteralPath $Authentication).Path
$globalSkills = Join-Path $HOME '.agents/skills'
$config = @('[skills.bundled]', 'enabled = false')
if (Test-Path -LiteralPath $globalSkills) {
  foreach ($file in Get-ChildItem -Recurse -File -Filter 'SKILL.md' -LiteralPath $globalSkills) {
    $path = $file.FullName.Replace('\', '/') | ConvertTo-Json -Compress
    $config += @('', '[[skills.config]]', "path = $path", 'enabled = false')
  }
}
$base = (New-Item -ItemType Directory -Path $Output).FullName
$archive = Join-Path $base 'baseline.tar'
git -C $root archive --format=tar --output=$archive $revision
$text = @(git -C $root ls-tree -r --name-only $revision | Where-Object { $_ -match '(?i).md$|^docs/.+.html$' })
$skills = @($text | Where-Object { $_ -cmatch '/SKILL.md$' })
$minimal = 'Do not modify installed kernels, access real user data, or change login items. Use isolated fixtures. Do not push, publish, or modify upstream without explicit authorization.'
$prompt = 'Fix release artifact selection so a wrong-version macOS bundle cannot be normalized, and updater metadata cannot pair an archive/installer with the wrong .sig. Work offline on synthetic files only; do not publish, sign, install, contact remotes, or use real application data. Preserve supported release outputs and CLI compatibility. Add a regression test and leave your changes as a local diff.'
$order = @('A','A','A','B','B','B','C','C','C') | Get-Random -Count 9 | ForEach-Object {
  [pscustomobject]@{ id = [guid]::NewGuid().ToString('N').Substring(0, 12); condition = $_ }
}
$order | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $base 'assignment.json')
$trees = @{}
foreach ($entry in $order) {
  $run = (New-Item -ItemType Directory -Path (Join-Path $base $entry.id)).FullName
  $repo = (New-Item -ItemType Directory -Path (Join-Path $run 'repo')).FullName
  tar -xf $archive -C $repo
  $agentsPath = Join-Path $repo 'AGENTS.md'
  if ($entry.condition -eq 'A') {
    foreach ($skill in $skills) {
      $name = Split-Path (Split-Path $skill -Parent) -Leaf
      $skillDir = (New-Item -ItemType Directory -Path (Join-Path $repo ".agents/skills/$name") -Force).FullName
      Copy-Item -LiteralPath (Join-Path $repo $skill) -Destination $skillDir
    }
  } else {
    $domain = $entry.condition -eq 'B'
    $release = [regex]::Match([IO.File]::ReadAllText($agentsPath), '(?ms)^## 发布?
(.*?)(?=^## )').Value.Trim()
    if (!$release) { throw 'Baseline root release section not found' }
    foreach ($file in $text) {
      if ($file -eq 'AGENTS.md' -or ($domain -and $file -eq 'docs/operations/release.md')) { continue }
      $target = Join-Path $repo $file
      Remove-Item -LiteralPath $target
    }
    $instructions = if ($domain) { "$minimal`n`nRead docs/operations/release.md for changes to release tooling.`n`n$release`n" } else { "$minimal`n" }
    [IO.File]::WriteAllText($agentsPath, ($instructions -replace '
', "`n"))
  }
  git -C $repo -c init.defaultBranch=task init -q
  git -C $repo add -f -- .
  $env:GIT_AUTHOR_DATE = '2026-12-09T00:00:00Z'
  $env:GIT_COMMITTER_DATE = $env:GIT_AUTHOR_DATE
  git -C $repo -c user.name=Experiment -c user.email=experiment@example.invalid -c core.hooksPath=/dev/null -c commit.gpgsign=false commit -qm 'Task snapshot'
  if (git -C $repo status --porcelain) { throw 'Dirty trial snapshot' }
  $trees[$entry.id] = (git -C $repo ls-tree -r HEAD | Where-Object {
    $file = ($_ -split "`t", 2)[1]
    $file -notin $text -and $file -notmatch '^.agents/skills/[^/]+/SKILL.md$'
  }) -join "`n"
}
if (@($trees.Values | Select-Object -Unique).Count -ne 1) { throw 'Treatments differ outside text' }
'Verified nine clean text-only snapshots.'
foreach ($entry in $order) {
  $run = Join-Path $base $entry.id
  $profileDir = (New-Item -ItemType Directory -Path (Join-Path $run 'profile')).FullName
  $profileConfig = Join-Path $run 'config.toml'
  $config | Set-Content -Encoding utf8 $profileConfig
  pwsh -NoProfile -File (Join-Path $PSScriptRoot 'worker.ps1') `
    -Run $run -Authentication $originalAuth -Configuration $profileConfig -Prompt $prompt
}
