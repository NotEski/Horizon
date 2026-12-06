# The Windows box: GitLab Runner with the shell executor (PowerShell 7), docs/ci-runners.md. Three runners, each a
# Windows service of its own local account, so a merge request's code never runs as an account whose work main or a
# release uses:
# - windows (horizon-windows, account horizon-ci): merge requests' Windows jobs (native clippy, the wasm cache tests)
#   and unprotected try runs' builds. Unprotected.
# - windows-main (horizon-windows-main, account horizon-main): the same jobs of main and the protected refs.
#   Protected.
# - windows-release (horizon-windows-release, account horizon-release): the Nightly's, the launcher's and
#   cargo-horizon-mod's Windows x64 and ARM64 release builds. Protected: protected branches and tags only. Holds no
#   secret but the launcher's CurseForge key (the launcher-build environment), which ships inside the launcher.
#
#   pwsh tools/ci/gitlab-runner-windows.ps1 create                  # the glab commands that create both runners
#   pwsh tools/ci/gitlab-runner-windows.ps1 install -TokenDir DIR   # as an administrator; again to update
#   pwsh tools/ci/gitlab-runner-windows.ps1 status
#
# DIR holds windows.token, windows-main.token and windows-release.token (the runners' authentication tokens) and
# horizon-ci.password, horizon-main.password and horizon-release.password (the accounts' passwords, which the services
# log on with): files, never arguments. gitlab-runner reads the token from CI_SERVER_TOKEN in its environment, and the
# service's account is set through WMI in this process, so neither shows in a process list. A job's account may read its
# runner's config.toml but not change it, and write only its builds folder. The accounts must exist (local users, not
# administrators). Needs Git for Windows, PowerShell 7, Python 3.13 on PATH,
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
  @{ Name = 'windows-main'; Tags = 'horizon-windows-main'; Access = 'ref_protected'; Account = 'horizon-main'; Limit = 1 },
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
      "-f locked=true | python3 -c 'import json,sys; print(json.load(sys.stdin)[`"token`"], end=`"`")' > $($r.Name).token"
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
    # A folder made under C:\ lets every signed-in user change it: gitlab-runner.exe and git-slim.sh here run for all
    # three accounts, so only administrators may change them.
    icacls $Root /inheritance:r /grant:r "Administrators:(OI)(CI)F" "SYSTEM:(OI)(CI)F" "Users:(OI)(CI)RX" | Out-Null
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
      $builds = Join-Path $dir 'builds'
      New-Item -ItemType Directory -Force -Path $builds | Out-Null
      # The service's account reads its folder (config.toml holds its token: nobody else may) and writes only builds\.
      icacls $dir /inheritance:r /grant:r "Administrators:(OI)(CI)F" "SYSTEM:(OI)(CI)F" "$($r.Account):(OI)(CI)RX" | Out-Null
      icacls $builds /grant:r "$($r.Account):(OI)(CI)M" | Out-Null
      $config = Join-Path $dir 'config.toml'
      Set-Content -LiteralPath $config -Value "concurrent = $($r.Limit)`ncheck_interval = 3`n" -Encoding utf8
      $env:CI_SERVER_TOKEN = Read-Secret (Join-Path $TokenDir "$($r.Name).token") 'glrt-'
      & $Exe register --non-interactive --config $config --url $Url --name $r.Name `
        --executor shell --shell pwsh --limit $r.Limit --builds-dir $builds --cache-dir (Join-Path $builds '.cache') `
        --pre-get-sources-script $slim | Out-Null
      $failed = $LASTEXITCODE -ne 0
      Remove-Item Env:CI_SERVER_TOKEN
      if ($failed) { throw "registering $($r.Name) failed" }
      if (-not (Get-Service $service -ErrorAction SilentlyContinue)) {
        & $Exe install --service $service --config $config --working-directory $dir
        if ($LASTEXITCODE -ne 0) { throw "installing the $service service failed" }
      }
      # The service logs on as its account; the password goes through WMI, never a command line.
      $password = Read-Secret (Join-Path $TokenDir "$($r.Account).password") ''
      $result = Get-CimInstance Win32_Service -Filter "Name='$service'" |
        Invoke-CimMethod -MethodName Change -Arguments @{ StartName = ".\$($r.Account)"; StartPassword = $password }
      Remove-Variable password
      if ($result.ReturnValue -ne 0) { throw "setting $service's account failed ($($result.ReturnValue))" }
      & $Exe start --service $service
      "registered and started $($r.Name) ($service, as $($r.Account))"
    }
  }
  'status' {
    foreach ($r in $Runners) {
      # Never `gitlab-runner list`: it prints the token.
      Get-Service "gitlab-runner-$($r.Name)" -ErrorAction SilentlyContinue | Format-Table -HideTableHeaders Name, Status
    }
    Get-PSDrive C | Format-Table -HideTableHeaders Used, Free
  }
}
