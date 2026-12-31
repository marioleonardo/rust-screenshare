#Requires -Version 5.1
<#
.SYNOPSIS
  Genera/aggiorna web.config IIS/ARR per teams.ambrasolutionsdev.it (da lanciare TU su IIS 192.168.1.42).

.DESCRIPTION
  Aggiunge O sostituisce la regola "Teams (teams.ambrasolutionsdev.it)" nel web.config
  del sito edge, apuntando a http://192.168.1.11:8113/{R:1} (nginx Lenovo, porta libera).
  Fa backup del file esistente (.bak-yyyyMMdd-HHmmss), valida l'XML, non ricarica IIS:
  dopo l'esecuzione ricicla il pool o esegui iisreset dal IIS Manager.

  Prerequisiti: URL Rewrite 2.x + ARR proxy abilitato, preserveHostHeader=true.

.EXAMPLE
  .\iis-teams.ps1
  .\iis-teams.ps1 -LenovoHost 192.168.1.11 -LenovoPort 8113 -OutputPath C:\inetpub\wwwroot\web.config
#>
param(
    [string]$LenovoHost = "192.168.1.11",
    [int]$LenovoPort = 8113,
    [string]$Domain = "teams.ambrasolutionsdev.it",
    [string]$OutputPath = "C:\inetpub\wwwroot\web.config",
    [switch]$WhatIf
)

$ErrorActionPreference = "Stop"
$templatePath = Join-Path $PSScriptRoot "iis-teams-web.config"
if (-not (Test-Path $templatePath)) { throw "Template mancante: $templatePath" }

$xml = Get-Content -Path $templatePath -Raw -Encoding UTF8
$xml = $xml.Replace("__LENOVO_HOST__", $LenovoHost).Replace("__LENOVO_PORT__", "$LenovoPort")
$xml = $xml.Replace("teams.ambrasolutionsdev.it", $Domain.ToLowerInvariant())

try { [xml]$null = $xml } catch { throw "web.config generato non valido: $($_.Exception.Message)" }

if ($WhatIf) {
    Write-Host "[WhatIf] web.config per $Domain -> $OutputPath (nessuna scrittura)"
    Write-Host $xml
    exit 0
}

if (Test-Path $OutputPath) {
    $backup = "$OutputPath.bak-$(Get-Date -Format yyyyMMdd-HHmmss)"
    Copy-Item -Path $OutputPath -Destination $backup
    Write-Host "Backup: $backup"
}

$dir = Split-Path -Parent $OutputPath
if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
Set-Content -Path $OutputPath -Value $xml -Encoding UTF8
Write-Host "OK: $OutputPath aggiornato per $Domain (edge -> http://${LenovoHost}:${LenovoPort})."
Write-Host "Ora ricicla il pool del sito o esegui iisreset, poi apri https://$Domain"
