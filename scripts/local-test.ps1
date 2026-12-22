<#
.SYNOPSIS
  Panoram's local test: Projord sign-in, agreeing and the AI relay, all on this computer.
  Nothing here touches the live services. Steps for people: docs/LOCAL-TEST.md.

.EXAMPLE
  .\scripts\local-test.ps1           # start everything (sets it up the first time)
  .\scripts\local-test.ps1 stop      # stop everything it started
  .\scripts\local-test.ps1 status    # what's running, and the memory it uses
  .\scripts\local-test.ps1 keys      # type the AI relay keys (hidden), saved for the local relay only
  .\scripts\local-test.ps1 prove     # check sign-in, agreeing, usage, relay and training end to end
  .\scripts\local-test.ps1 build     # rebuild the test copy of Panoram
  .\scripts\local-test.ps1 emails    # the emails the local server would have sent (codes), newest last
  .\scripts\local-test.ps1 start -ServersOnly   # the servers without the test copy
#>
param(
  [ValidateSet('start', 'stop', 'status', 'keys', 'prove', 'build', 'setup', 'emails')] [string]$Action = 'start',
  # Where the database, servers' data, keys, logs and the test copy's data live. By default the
  # folder holding this panoram worktree (E:\projord-local).
  [string]$Root = '',
  [string]$AccountsRepo = 'C:\laragon\www\projord-accounts',
  [string]$StripeSandboxVars = 'C:\laragon\www\pa-checkout\.dev.vars',
  [string]$Playwright = 'C:\laragon\www\panomus\node_modules\playwright',
  [switch]$ServersOnly
)
$ErrorActionPreference = 'Stop'
$Panoram = Split-Path $PSScriptRoot -Parent
if (-not $Root) { $Root = Split-Path $Panoram -Parent }
$Accounts = Join-Path $Root 'pa-local'
$PgBin = Join-Path $Root 'pgsql\bin'
$PgData = Join-Path $Root 'pgdata'
$Keys = Join-Path $Root 'keys'
$Logs = Join-Path $Root 'logs'
$State = Join-Path $Root 'state'
$Data = Join-Path $Root 'panoram-data'
$Tmp = Join-Path $Root 'tmp'
$RunFile = Join-Path $Root 'running.json'
$Exe = Join-Path $Panoram 'target\local-test\Panoram.exe'
$Wrangler = Join-Path $Accounts 'node_modules\wrangler\bin\wrangler.js'
$PgPort = 54329
$Ports = [ordered]@{ accounts = 8811; agreement = 8812; tester = 8813 }
$TestEmail = 'local-test@example.com'
$TestPassword = 'Panoram-Local-Test-2026'
$PgUrl = "postgres://accounts_service:accounts-local@127.0.0.1:$PgPort/projord_accounts"
$Utf8 = New-Object System.Text.UTF8Encoding $false

function Say($text) { Write-Host $text }

# --- Processes ------------------------------------------------------------------------------------

function Read-Running {
  if (Test-Path $RunFile) { return (Get-Content $RunFile -Raw | ConvertFrom-Json) }
  return New-Object PSObject
}
function Save-Running($name, $proc) {
  $r = Read-Running
  $r | Add-Member -Force -NotePropertyName $name -NotePropertyValue @{ pid = $proc.Id; started = $proc.StartTime.ToString('o') }
  [IO.File]::WriteAllText($RunFile, ($r | ConvertTo-Json), $Utf8)
}
function Forget-Running($name) {
  $r = Read-Running
  $r.PSObject.Properties.Remove($name)
  [IO.File]::WriteAllText($RunFile, ($r | ConvertTo-Json), $Utf8)
}
# The process recorded under $name, if it's still that one (same id and start time).
function Get-Recorded($name) {
  $r = (Read-Running).$name
  if (-not $r) { return $null }
  $p = Get-Process -Id $r.pid -ErrorAction SilentlyContinue
  if ($p -and $p.StartTime.ToString('o') -eq $r.started) { return $p }
  return $null
}
function Stop-Tree([int]$id) {
  Get-CimInstance Win32_Process -Filter "ParentProcessId=$id" | ForEach-Object { Stop-Tree $_.ProcessId }
  Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
}
function Get-TreeMemory([int]$id) {
  $sum = (Get-Process -Id $id -ErrorAction SilentlyContinue).WorkingSet64
  Get-CimInstance Win32_Process -Filter "ParentProcessId=$id" | ForEach-Object { $sum += Get-TreeMemory $_.ProcessId }
  return [int64]$sum
}
function Test-Port([int]$port) {
  $c = New-Object Net.Sockets.TcpClient
  try { $c.Connect('127.0.0.1', $port); return $true } catch { return $false } finally { $c.Dispose() }
}
function Wait-Port([int]$port, [string]$what, [int]$seconds = 90) {
  $until = (Get-Date).AddSeconds($seconds)
  while ((Get-Date) -lt $until) { if (Test-Port $port) { return }; Start-Sleep -Milliseconds 500 }
  throw "$what didn't start in $seconds seconds. Its log is in $Logs."
}
# Runs a program with no window and waits for it; output goes to a log.
function Invoke-Hidden($file, [string[]]$arguments, $log) {
  $p = Start-Process -FilePath $file -ArgumentList $arguments -WindowStyle Hidden -PassThru -Wait `
    -RedirectStandardOutput "$log.out.log" -RedirectStandardError "$log.err.log"
  return $p.ExitCode
}
function Set-WorkerEnvironment {
  $env:TEMP = $Tmp; $env:TMP = $Tmp
  $env:WRANGLER_LOG_PATH = $Logs
  $env:WRANGLER_SEND_METRICS = 'false'
  $env:WRANGLER_HIDE_BANNER = 'true'
  $env:CLOUDFLARE_HYPERDRIVE_LOCAL_CONNECTION_STRING_HYPERDRIVE = $PgUrl
}
function Start-Worker($name, $dir, [string[]]$extra) {
  if (Get-Recorded $name) { Say "  $name is already running"; return }
  $port = $Ports[$name]
  if (Test-Port $port) { throw "Port $port is taken by another program, so $name can't start." }
  $inspector = $port + 500
  $arguments = @("`"$Wrangler`"", 'dev', '--local', '--ip', '127.0.0.1', '--port', $port, '--local-upstream', "127.0.0.1:$port",
    '--inspector-port', $inspector, '--persist-to', "`"$(Join-Path $State $name)`"", '--show-interactive-dev-session=false') + $extra
  $p = Start-Process -FilePath node -ArgumentList $arguments -WorkingDirectory $dir -WindowStyle Hidden -PassThru `
    -RedirectStandardOutput (Join-Path $Logs "$name.out.log") -RedirectStandardError (Join-Path $Logs "$name.err.log")
  Save-Running $name $p
  Wait-Port $port $name
  Say "  ${name}: http://127.0.0.1:$port"
}

# --- Database -------------------------------------------------------------------------------------

function Invoke-Psql([string[]]$arguments) {
  $env:PGPASSWORD = 'postgres'
  $env:PGOPTIONS = '-c client_min_messages=warning'
  # psql's notices go to stderr, which Windows PowerShell would treat as a failure; the exit code says.
  $ErrorActionPreference = 'Continue'
  $out = & (Join-Path $PgBin 'psql.exe') -h 127.0.0.1 -p $PgPort -U postgres -v ON_ERROR_STOP=1 -qAt @arguments 2>&1
  if ($LASTEXITCODE -ne 0) { throw "Database: $($out | Out-String)" }
  return $out
}
function Start-Database {
  if (Test-Port $PgPort) { return }
  $p = Start-Process -FilePath (Join-Path $PgBin 'pg_ctl.exe') -ArgumentList @('start', '-D', "`"$PgData`"", '-l', "`"$(Join-Path $Logs 'postgres.log')`"") -WindowStyle Hidden -PassThru
  Wait-Port $PgPort 'The database' 60
  # pg_ctl leaves postgres running on its own; postgres.pid in the data folder names it.
  $pidLine = Get-Content (Join-Path $PgData 'postmaster.pid') -TotalCount 1
  Save-Running 'database' (Get-Process -Id ([int]$pidLine))
  Say "  database: 127.0.0.1:$PgPort"
}
function Stop-Database {
  if (Test-Port $PgPort) {
    [void](Invoke-Hidden (Join-Path $PgBin 'pg_ctl.exe') @('stop', '-D', "`"$PgData`"", '-m', 'fast') (Join-Path $Logs 'pg_ctl-stop'))
    Say '  database stopped'
  }
  Forget-Running 'database'
}

function Install-Database {
  if (-not (Test-Path (Join-Path $PgBin 'pg_ctl.exe'))) {
    Say 'Downloading PostgreSQL 17 (about 330 MB, once)...'
    $zip = Join-Path $Root 'downloads\pg17.zip'
    New-Item -ItemType Directory -Force (Split-Path $zip) | Out-Null
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -UseBasicParsing -Uri 'https://get.enterprisedb.com/postgresql/postgresql-17.6-1-windows-x64-binaries.zip' -OutFile $zip
    $unpacked = Join-Path $Root 'downloads\pg'
    Expand-Archive $zip -DestinationPath $unpacked -Force
    Move-Item (Join-Path $unpacked 'pgsql') (Join-Path $Root 'pgsql')
    Remove-Item $unpacked -Recurse -Force
  }
  if (-not (Test-Path (Join-Path $PgData 'PG_VERSION'))) {
    Say 'Making the local database...'
    $pw = Join-Path $Tmp 'pw.txt'
    [IO.File]::WriteAllText($pw, 'postgres')
    try {
      $code = Invoke-Hidden (Join-Path $PgBin 'initdb.exe') @('-D', "`"$PgData`"", '-U', 'postgres', "--pwfile=`"$pw`"", '-A', 'scram-sha-256', '-E', 'UTF8', '--locale=C') (Join-Path $Logs 'initdb')
      if ($code -ne 0) { throw "initdb failed; see $Logs\initdb.err.log" }
    } finally { Remove-Item $pw -ErrorAction SilentlyContinue }
    Add-Content (Join-Path $PgData 'postgresql.conf') "`n# Panoram local test`nport = $PgPort`nlisten_addresses = '127.0.0.1'`nshared_buffers = 32MB`nmax_connections = 40`n"
  }
  Start-Database
  if (-not (Invoke-Psql @('-c', "select 1 from pg_database where datname = 'projord_accounts'"))) {
    [void](Invoke-Psql @('-c', 'create database projord_accounts'))
  }
  $db = @('-d', 'projord_accounts')
  [void](Invoke-Psql ($db + @('-f', (Join-Path $PSScriptRoot 'local-test\supabase-shim.sql'))))
  $done = @(Invoke-Psql ($db + @('-c', 'select name from public.local_migrations')))
  foreach ($f in Get-ChildItem (Join-Path $Accounts 'supabase\migrations\*.sql') | Sort-Object Name) {
    if ($done -contains $f.Name) { continue }
    [void](Invoke-Psql ($db + @('-1', '-f', $f.FullName)))
    [void](Invoke-Psql ($db + @('-c', "insert into public.local_migrations (name) values ('$($f.Name)')")))
    Say "  migration $($f.Name)"
  }
  [void](Invoke-Psql ($db + @('-c', "alter role accounts_service password 'accounts-local'")))
  # The test account.
  [void](Invoke-Psql ($db + @('-c', "insert into accounts.accounts (email, password_hash, email_confirmed_at) values ('$TestEmail', accounts.hash_password('$TestPassword'), now()) on conflict (email) do nothing")))
}

# --- Setup ----------------------------------------------------------------------------------------

function Get-DevVars($path) {
  $vars = [ordered]@{}
  if (Test-Path $path) {
    foreach ($line in Get-Content $path) { if ($line -match '^([A-Z0-9_]+)=(.*)$') { $vars[$Matches[1]] = $Matches[2] } }
  }
  return $vars
}
function Set-DevVar($path, $name, $value) {
  $lines = @()
  if (Test-Path $path) { $lines = @(Get-Content $path | Where-Object { $_ -notmatch "^$name=" }) }
  $lines += "$name=$value"
  [IO.File]::WriteAllText($path, (($lines -join "`n") + "`n"), $Utf8)
}

function Install-Accounts {
  if (-not (Test-Path $Accounts)) {
    Say 'Making the accounts worktree (branch local-test)...'
    git -C $AccountsRepo worktree add $Accounts local-test
  }
  if (-not (Test-Path $Wrangler)) {
    Say 'Installing the accounts packages...'
    Push-Location $Accounts; try { npm ci --no-audit --no-fund } finally { Pop-Location }
  }
  Say 'Building the accounts site...'
  Push-Location $Accounts
  try { node node_modules\vite\bin\vite.js build --logLevel error; if ($LASTEXITCODE -ne 0) { throw 'The accounts site did not build.' } } finally { Pop-Location }

  node (Join-Path $PSScriptRoot 'local-test\make-keys.mjs') $Keys
  if ($LASTEXITCODE -ne 0) { throw 'Making the local keys failed.' }

  $devVars = Join-Path $Accounts '.dev.vars'
  $have = Get-DevVars $devVars
  if (-not $have.Contains('JWT_PRIVATE_JWK')) {
    $jwk = (Get-DevVars (Join-Path $Keys 'accounts.dev.vars'))['JWT_PRIVATE_JWK']
    Set-DevVar $devVars 'JWT_PRIVATE_JWK' $jwk
  }
  # Stripe: sandbox keys only, copied from the checkout worktree.
  $stripe = Get-DevVars $StripeSandboxVars
  foreach ($k in 'STRIPE_SECRET_KEY', 'STRIPE_PUBLISHABLE_KEY') {
    if ($have.Contains($k) -or -not $stripe.Contains($k)) { continue }
    $v = $stripe[$k].Trim("'", '"')
    if ($v -notmatch '^(rk_test_|sk_test_|pk_test_)') { Say "  $k in $StripeSandboxVars isn't a sandbox key: not copied"; continue }
    Set-DevVar $devVars $k $stripe[$k]
  }
  Set-DevVar $devVars 'SITE_ORIGIN' "http://127.0.0.1:$($Ports.accounts)"
  # No email service here: emails are written to the accounts log instead (see 'emails').
  Set-DevVar $devVars 'EMAIL_DRY_RUN' '1'
}

function Copy-Models {
  $mine = Join-Path $Data 'models'
  $theirs = Join-Path $env:LOCALAPPDATA 'Panoram\models'
  if ((Test-Path $mine) -or -not (Test-Path $theirs)) { return }
  Say 'Copying the AI models from your normal Panoram (about 4 GB, once)...'
  New-Item -ItemType Directory -Force $mine | Out-Null
  $p = Start-Process robocopy -ArgumentList @("`"$theirs`"", "`"$mine`"", '/E', '/NFL', '/NDL', '/NJH', '/NJS', '/NP', '/MT:8') -WindowStyle Hidden -PassThru -Wait
  if ($p.ExitCode -ge 8) { throw "Copying the models failed (robocopy $($p.ExitCode))." }
}

function Build-Panoram {
  Say 'Building the test copy of Panoram (the first time takes a while)...'
  $env:TEMP = $Tmp; $env:TMP = $Tmp
  $env:PANORAM_LOCAL_RECEIPT_KEY = (Get-Content (Join-Path $Keys 'receipt.pub') -Raw).Trim()
  $env:PANORAM_LOCAL_APP_DIR = $Data
  Push-Location $Panoram
  try {
    cargo build --profile local-test --features local-servers -j 4
    if ($LASTEXITCODE -ne 0) { throw 'The test copy did not build.' }
  } finally { Pop-Location }
}

function Install-All {
  New-Item -ItemType Directory -Force $Root, $Logs, $State, $Tmp, $Data | Out-Null
  Install-Accounts
  Install-Database
  Copy-Models
  if (-not (Test-Path $Exe)) { Build-Panoram }
}

# --- Actions --------------------------------------------------------------------------------------

function Start-All {
  Install-All
  Say 'Starting...'
  Set-WorkerEnvironment
  Start-Database
  Start-Worker 'accounts' $Accounts @()
  $live = (Get-Content (Join-Path $Panoram 'cloud\agreement\wrangler.jsonc') | Where-Object { $_ -notmatch '^\s*//' }) -join "`n" | ConvertFrom-Json
  $vars = foreach ($k in 'TERMS_VERSION', 'NOTICES', 'TRAINING_TERMS_VERSION', 'TRAINING_NOTICES') { '--var'; "${k}:$($live.vars.$k)" }
  Start-Worker 'agreement' (Join-Path $Panoram 'cloud\agreement') (@('-c', 'wrangler.local.jsonc', '--env-file', "`"$(Join-Path $Keys 'agreement.dev.vars')`"") + $vars)
  Start-Worker 'tester' (Join-Path $Panoram 'cloud\tester') @('-c', 'wrangler.local.jsonc', '--env-file', "`"$(Join-Path $Keys 'tester.dev.vars')`"")
  if (-not $ServersOnly) {
    if (Get-Recorded 'panoram') { Say '  the test copy of Panoram is already running' }
    else {
      # Only one Panoram runs at a time: the normal copy closes so the test copy can open.
      Get-Process Panoram -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path -notlike "$Root\*" } | ForEach-Object {
        Stop-Process -Id $_.Id -Force
        Say "  closed the normal Panoram ($($_.Path)): only one copy runs at a time"
      }
      $p = Start-Process -FilePath $Exe -WorkingDirectory (Split-Path $Exe) -PassThru `
        -RedirectStandardOutput (Join-Path $Logs 'panoram.out.log') -RedirectStandardError (Join-Path $Logs 'panoram.err.log')
      Save-Running 'panoram' $p
      Say '  the test copy of Panoram is open'
    }
  }
  Say ''
  Say "Test account: $TestEmail, password $TestPassword"
  Say "Accounts site: http://127.0.0.1:$($Ports.accounts)/account"
  $relay = Get-DevVars (Join-Path $Accounts '.dev.vars')
  if (-not ($relay.Contains('GEMINI_API_KEY') -or $relay.Contains('ANTHROPIC_API_KEY') -or $relay.Contains('OPENAI_RELAY_API_KEY'))) {
    Say "No AI relay keys yet: Projord's AI will say it isn't available. Add them with: .\scripts\local-test.ps1 keys"
  }
  Say 'Stop it all with: .\scripts\local-test.ps1 stop'
}

function Stop-All {
  $p = Get-Recorded 'panoram'
  if ($p) { Stop-Process -Id $p.Id -Force; Say '  the test copy of Panoram closed' }
  Forget-Running 'panoram'
  foreach ($name in 'tester', 'agreement', 'accounts') {
    $p = Get-Recorded $name
    if ($p) { Stop-Tree $p.Id; Say "  $name stopped" }
    Forget-Running $name
  }
  Stop-Database
}

function Show-Status {
  $total = [int64]0
  foreach ($name in @('database') + @($Ports.Keys) + @('panoram')) {
    $p = Get-Recorded $name
    if ($name -eq 'database' -and -not $p -and (Test-Port $PgPort)) { $p = Get-Process -Id ([int](Get-Content (Join-Path $PgData 'postmaster.pid') -TotalCount 1)) -ErrorAction SilentlyContinue }
    if (-not $p) { Say ("{0,-10} stopped" -f $name); continue }
    $mem = if ($name -eq 'database') { (Get-Process postgres -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$PgBin*" } | Measure-Object WorkingSet64 -Sum).Sum } else { Get-TreeMemory $p.Id }
    $total += $mem
    Say ("{0,-10} running, {1,5:N0} MB" -f $name, ($mem / 1MB))
  }
  Say ("{0,-10} {1,13:N0} MB" -f 'in all', ($total / 1MB))
}

function Set-RelayKeys {
  $devVars = Join-Path $Accounts '.dev.vars'
  Say 'Paste each key and press Enter (nothing shows as you paste). Leave one empty to keep it as it is.'
  foreach ($name in 'GEMINI_API_KEY', 'ANTHROPIC_API_KEY', 'OPENAI_RELAY_API_KEY', 'PERPLEXITY_API_KEY', 'PARALLEL_API_KEY') {
    $secure = Read-Host -AsSecureString $name
    $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try { $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr) }
    if ($plain) { Set-DevVar $devVars $name $plain.Trim(); Say "  $name saved" }
    $plain = $null
  }
  if (Get-Recorded 'accounts') {
    Say 'Restarting the accounts server so it uses them...'
    Stop-Tree (Get-Recorded 'accounts').Id; Forget-Running 'accounts'
    Set-WorkerEnvironment
    Start-Worker 'accounts' $Accounts @()
  }
}

function Invoke-Proof {
  foreach ($name in $Ports.Keys) { if (-not (Test-Port $Ports[$name])) { throw "$name isn't running: start it first (.\scripts\local-test.ps1 start -ServersOnly)." } }
  Say '1. The servers, as Panoram and a person in the browser use them:'
  $env:TEMP = $Tmp
  node (Join-Path $PSScriptRoot 'local-test\prove.mjs') "http://127.0.0.1:$($Ports.accounts)" $Playwright
  $web = $LASTEXITCODE
  Say ''
  Say "2. Panoram's own code against them (cargo test local_round_trip):"
  $env:PANORAM_LOCAL_RECEIPT_KEY = (Get-Content (Join-Path $Keys 'receipt.pub') -Raw).Trim()
  $env:PANORAM_LOCAL_APP_DIR = $Data
  Push-Location $Panoram
  try { cargo test --profile local-test --features local-servers -j 4 local_round_trip -- --ignored --nocapture } finally { Pop-Location }
  $app = $LASTEXITCODE
  if ($web -ne 0 -or $app -ne 0) { throw 'Some checks failed (above).' }
  Say 'Everything checked out.'
}

# The emails the local accounts server would have sent (EMAIL_DRY_RUN), newest last.
function Show-Emails {
  $log = Join-Path $Logs 'accounts.out.log'
  $found = Select-String -Path $log -Pattern '^EMAIL_DRY_RUN (\{.*)$' -Encoding utf8 -ErrorAction SilentlyContinue | Select-Object -Last 5
  if (-not $found) { Say 'No emails yet. Sign up, or reset a password, on the local site first.'; return }
  foreach ($m in $found) {
    try { $e = $m.Matches[0].Groups[1].Value | ConvertFrom-Json } catch { continue }
    Say ''; Say "To: $($e.to)"; Say "Subject: $($e.subject)"; Say $e.text
  }
}

New-Item -ItemType Directory -Force $Logs, $Tmp | Out-Null
switch ($Action) {
  'setup' { Install-All }
  'start' { Start-All }
  'stop' { Stop-All }
  'status' { Show-Status }
  'keys' { Set-RelayKeys }
  'prove' { Invoke-Proof }
  'build' { Build-Panoram }
  'emails' { Show-Emails }
}
