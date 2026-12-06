# The Windows box: GitLab Runner with the shell executor (PowerShell 7), docs/ci-runners.md. Two runners, each a Windows
# service of its own local account, so a merge request's code never runs as the account that builds what players
# download:
# - windows (horizon-windows, account horizon-ci): merge requests' and main's Windows jobs (native clippy, the wasm
#   cache tests, try runs' builds). Unprotected.
# - windows-release (horizon-windows-release, account horizon-release): the Nightly's, the launcher's and
#   cargo-horizon-mod's Windows x64 and ARM64 release builds. Protected: protected branches and tags only. Holds no
#   secret but the launcher's CurseForge key (the launcher-build environment), which ships inside the launcher.
#
#   pwsh tools/ci/gitlab-runner-windows.ps1 create                  # the glab commands that create both runners
#   pwsh tools/ci/gitlab-runner-windows.ps1 install -TokenDir DIR   # as an administrator; again to update
#   pwsh tools/ci/gitlab-runner-windows.ps1 status
#
# DIR holds windows.token and windows-release.token (the runners' authentication tokens) and horizon-ci.password and
# horizon-release.password (the two accounts' passwords, which the services log on with): files, never arguments.
# The accounts must exist (local users, not administrators). Needs Git for Windows, PowerShell 7, Python 3.13 on PATH,
# rustup, Visual Studio's C++ build tools (x64 and ARM64), 7-Zip and Inno Setup for the launcher's setup.
param(
  [Parameter(Position = 0)][ValidateSet('create', 'install', 'status')][string]$Step = 'status',
  [string]$TokenDir
)
$ErrorActionPreference = 'Stop'
$ProjectId = 89912221
$Url = 'https://gitlab.com'
$Root = 'C:\GitLab-Runner'
$Exe = Join-Path $Root 'gitlab-runner.exe'
# name, tags, access level, account, job limit
$Runners = @(
  @{ Name = 'windows'; Tags = 'horizon-windows'; Access = 'not_protected'; Account = 'horizon-ci'; Limit = 2 },
  @{ Name = 'windows-release'; Tags = 'horizon-windows-release'; Access = 'ref_protected'; Account = 'horizon-release'; Limit = 1 }
)

function Read-Secret([string]$Path, [string]$Prefix) {
  if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { throw "no file $Path (see: create)" }
  $value = (Get-Content -LiteralPath $Path -Raw).Trim()
  if ($Prefix -and -not $value.StartsWith($Prefix)) { throw "$Path holds no runner authentication token ($Prefix...)" }
  return $value
}

switch ($Step) {
  'create' {
    "# Run where glab is signed in as a maintainer of horizon-rust/horizon, then copy the token files here."
    foreach ($r in $Runners) {
      "glab api --method POST user/runners -f runner_type=project_type -f project_id=$ProjectId " +
      "-f description=$($r.Name) -f tag_list=$($r.Tags) -f access_level=$($r.Access) -f run_untagged=false " +
      "-f locked=true --jq .token > $($r.Name).token"
    }
  }
  'install' {
    if (-not $TokenDir) { throw 'install needs -TokenDir DIR' }
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
      [Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) { throw 'run install as an administrator' }
    # Every token and password first, before anything changes.
    foreach ($r in $Runners) {
      $null = Read-Secret (Join-Path $TokenDir "$($r.Name).token") 'glrt-'
      $null = Read-Secret (Join-Path $TokenDir "$($r.Account).password") ''
    }
    New-Item -ItemType Directory -Force -Path $Root | Out-Null
    # GitLab's own build and its published checksum.
    $base = 'https://gitlab-runner-downloads.s3.amazonaws.com/latest'
    $download = Join-Path $Root 'gitlab-runner.download'
    Invoke-WebRequest "$base/binaries/gitlab-runner-windows-amd64.exe" -OutFile $download
    $sums = (Invoke-WebRequest "$base/release.sha256").Content -split "`n"
    $want = ($sums | Where-Object { $_ -match 'binaries/gitlab-runner-windows-amd64\.exe$' }) -replace '\s.*$', ''
    $have = (Get-FileHash $download -Algorithm SHA256).Hash.ToLower()
    if (-not $want -or $want -ne $have) { throw "gitlab-runner checksum mismatch ($have)" }
    foreach ($r in $Runners) {
      $service = "gitlab-runner-$($r.Name)"
      if (Get-Service $service -ErrorAction SilentlyContinue) { & $Exe stop --service $service 2>$null }
    }
    Move-Item -Force $download $Exe
    # Before each fetch, git-slim.sh keeps the persistent checkout's .git small: a copy taken from this checkout.
    Copy-Item (Join-Path $PSScriptRoot 'git-slim.sh') (Join-Path $Root 'git-slim.sh')
    $slim = "& 'C:\Program Files\Git\bin\bash.exe' C:/GitLab-Runner/git-slim.sh (`$env:CI_PROJECT_DIR -replace '\\','/')"
    foreach ($r in $Runners) {
      $dir = Join-Path $Root $r.Name
      $service = "gitlab-runner-$($r.Name)"
      New-Item -ItemType Directory -Force -Path (Join-Path $dir 'builds') | Out-Null
      # Only the service's account (and administrators) may read its folder: config.toml holds its token.
      icacls $dir /inheritance:r /grant:r "Administrators:(OI)(CI)F" "SYSTEM:(OI)(CI)F" "$($r.Account):(OI)(CI)M" | Out-Null
      $config = Join-Path $dir 'config.toml'
      Set-Content -LiteralPath $config -Value "concurrent = $($r.Limit)`ncheck_interval = 3`n" -Encoding utf8
      $token = Read-Secret (Join-Path $TokenDir "$($r.Name).token") 'glrt-'
      & $Exe register --non-interactive --config $config --url $Url --token $token --name $r.Name `
        --executor shell --shell pwsh --limit $r.Limit --builds-dir (Join-Path $dir 'builds') `
        --pre-get-sources-script $slim | Out-Null
      if ($LASTEXITCODE -ne 0) { throw "registering $($r.Name) failed" }
      Remove-Variable token
      if (-not (Get-Service $service -ErrorAction SilentlyContinue)) {
        $password = Read-Secret (Join-Path $TokenDir "$($r.Account).password") ''
        & $Exe install --service $service --config $config --working-directory $dir --user ".\$($r.Account)" `
          --password $password
        Remove-Variable password
        if ($LASTEXITCODE -ne 0) { throw "installing the $service service failed" }
      }
      & $Exe start --service $service
      "registered and started $($r.Name) ($service, as $($r.Account))"
    }
  }
  'status' {
    foreach ($r in $Runners) {
      Get-Service "gitlab-runner-$($r.Name)" -ErrorAction SilentlyContinue | Format-Table -HideTableHeaders Name, Status
      & $Exe list --config (Join-Path (Join-Path $Root $r.Name) 'config.toml')
    }
    Get-PSDrive C | Format-Table -HideTableHeaders Used, Free
  }
}
