#Requires -Version 5.1
<#
.SYNOPSIS
  Abilita il passaggio WebSocket su IIS/ARR per teams.ambrasolutionsdev.it.
  Da lanciare TU come Amministratore su IIS 192.168.1.42.

.DESCRIPTION
  Diagnosi 31/12/2026: via IIS l'handshake GET /team arriva a nginx sul Lenovo
  (HTTP 101 nei log) ma i frame non passano: dal browser la risposta e' 0 byte
  e la connessione cade dopo ~4 s ("Connessione persa, riprovo..."); con curl
  HTTP/2 IIS risponde 400 "Upgrade header did not include 'websocket'".
  Relay e nginx da loopback rispondono invece subito. Causa tipica: app pool
  senza protocollo "ws" e/o sezione websockets disabilitata, quindi ARR non
  instaura il tunnel WebSocket dopo il 101.

  Lo script usa solo appcmd (NON riscrive web.config):
   1. backup di applicationHost.config (appcmd add backup)
   2. trova il sito con binding teams/wildcard https e il suo app pool
   3. aggiunge "ws" a enabledProtocols del pool (conserva gli altri)
   4. abilita system.webServer/websockets e il proxy ARR (preserveHostHeader)
      a livello di sito
   5. ricicla il pool (salvo -NoRecycle) e stampa le verifiche

  Ripristino:  appcmd restore backup "<nome backup stampato>"
               poi iisreset.

.PARAMETER SiteName
  (opzionale) nome del sito da correggere; default: rilevamento automatico.

.PARAMETER NoRecycle
  Non ricicla l'app pool alla fine (le modifiche ai protocolli richiedono
  comunque un recycle per essere attive: fallo dal IIS Manager).

.EXAMPLE
  .\iis-websocket-fix.ps1
  .\iis-websocket-fix.ps1 -SiteName "Default Web Site" -NoRecycle
#>
param(
    [string]$SiteName = "",
    [switch]$NoRecycle
)

$ErrorActionPreference = "Stop"

# --- deve girare da PowerShell elevata ---
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Esegui da PowerShell come Amministratore (tasto destro > Esegui come amministratore)."
}

$appcmd = Join-Path $env:windir "system32\inetsrv\appcmd.exe"
if (-not (Test-Path $appcmd)) { throw "appcmd non trovato: $appcmd" }

function Get-Appcmd {
    param([string[]]$Args)
    $out = & $appcmd @Args
    if ($LASTEXITCODE -ne 0) { throw "appcmd $($Args -join ' ') -> exit $LASTEXITCODE" }
    return @($out | ForEach-Object { "$_".Trim() } | Where-Object { $_ -ne "" })
}
function Set-Appcmd {
    param([string[]]$Args)
    $out = & $appcmd @Args
    if ($LASTEXITCODE -ne 0) { throw "appcmd $($Args -join ' ') -> exit $LASTEXITCODE" }
    Write-Host "  OK appcmd $($Args -join ' ')"
}

Write-Host "== Siti e binding =="
$names = Get-Appcmd @("list", "site", "/text:name")
foreach ($n in $names) {
    $b = (Get-Appcmd @("list", "site", $n, "/text:bindings")) -join " ; "
    Write-Host "  $n  ->  $b"
}
if ($names.Count -eq 0) { throw "Nessun sito trovato." }

# --- scelta del sito: teams esatto > wildcard > https senza host ---
$chosen = $SiteName
if ($chosen -eq "") {
    foreach ($pattern in @("*teams.ambrasolutionsdev.it*", "*.ambrasolutionsdev.it*", ":443:*")) {
        foreach ($n in $names) {
            $b = (Get-Appcmd @("list", "site", $n, "/text:bindings")) -join " "
            if ($b -like $pattern) { $chosen = $n; break }
        }
        if ($chosen -ne "") { break }
    }
}
if ($chosen -eq "") {
    throw "Sito non individuato in automatico. Rilancia con -SiteName '<nome>' (vedi elenco sopra)."
}
Write-Host "== Sito scelto: $chosen =="

# --- app pool del sito ---
$pools = Get-Appcmd @("list", "app", "$chosen/", "/text:applicationPool") | Select-Object -Unique
if ($pools.Count -eq 0) { throw "App pool non trovato per il sito $chosen." }
$pool = $pools[0]
Write-Host "== App pool: $pool =="

# --- 1) backup configurazione IIS ---
$backup = "pre-teams-websocket-" + (Get-Date -Format "yyyyMMdd-HHmmss")
Set-Appcmd @("add", "backup", $backup)
Write-Host "  Backup creato: $backup (ripristino: appcmd restore backup `"$backup`")"

# --- 2) enabledProtocols += ws (conservando gli esistenti) ---
$current = (Get-Appcmd @("list", "apppool", $pool, "/text:enabledProtocols") | Select-Object -First 1)
$parts = @($current -split "," | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne "" })
Write-Host "  Protocolli attuali: $($parts -join ',')"
foreach ($need in @("http", "https", "ws")) {
    if ($parts -notcontains $need) { $parts += $need }
}
Set-Appcmd @("set", "apppool", $pool, "/enabledProtocols:$($parts -join ',')")

# --- 3) sezione websockets + proxy ARR sul sito ---
Set-Appcmd @("set", "config", $chosen, "/section:system.webServer/websockets", "/enabled:true")
Set-Appcmd @("set", "config", $chosen, "/section:system.webServer/proxy", "/enabled:true", "/preserveHostHeader:true")

# --- 4) stato finale ---
Write-Host "== Stato finale =="
Write-Host "  enabledProtocols: $((Get-Appcmd @('list','apppool',$pool,'/text:enabledProtocols') | Select-Object -First 1))"
try { Get-Appcmd @("list", "config", $chosen, "/section:system.webServer/websockets") | ForEach-Object { Write-Host "  $_" } } catch { Write-Host "  (websockets: lettura stato non disponibile)" }
try { Get-Appcmd @("list", "config", $chosen, "/section:system.webServer/proxy") | ForEach-Object { Write-Host "  $_" } } catch { Write-Host "  (proxy: lettura stato non disponibile)" }

# --- 5) recycle ---
if ($NoRecycle) {
    Write-Host "  -NoRecycle: ricicla ora il pool '$pool' dal IIS Manager per attivare 'ws'."
} else {
    Write-Host "  Riciclo il pool '$pool' (breve interruzione per i siti che lo usano)..."
    Set-Appcmd @("recycle", "apppool", $pool)
}

Write-Host ""
Write-Host "Fatto. Verifica (dopo il recycle, ricarica https://teams.ambrasolutionsdev.it):"
Write-Host "  curl.exe -sk https://teams.ambrasolutionsdev.it/health"
Write-Host "  curl.exe -sk --http1.1 -i -m 5 -H `"Connection: Upgrade`" -H `"Upgrade: websocket`" -H `"Sec-WebSocket-Version: 13`" -H `"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==`" https://teams.ambrasolutionsdev.it/team"
Write-Host "Atteso: health 'ok' e handshake 101. Poi fai login dal browser: la pagina deve mostrare 'Collegato come ...' invece di 'Connessione persa'."
