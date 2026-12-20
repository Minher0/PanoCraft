<#
.SYNOPSIS
  Downloads and assembles PanoCraft's Windows engine into ./engine:

    engine/hugin/bin        Hugin command line tools + enblend/verdandi (from the official MSI)
    engine/hugin/share      Hugin data (Celeste sky model)
    engine/ffmpeg/bin       ffmpeg.exe (stable "essentials" build)
    engine/onnxruntime      onnxruntime.dll (DirectML build) + DirectML.dll
    engine/LICENSES         licences of everything above

.EXAMPLE
  pwsh scripts/fetch-engine.ps1
  pwsh scripts/fetch-engine.ps1 -HuginVersion 2025.0.1 -Force
#>
param(
  [string]$HuginVersion = "2025.0.1",
  [string]$FfmpegVersion = "",   # empty = latest stable release
  [string]$OnnxRuntimeVersion = "1.24.4",
  [string]$DirectMLVersion = "1.15.4",
  [switch]$Force
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"   # Invoke-WebRequest is 10x faster without it

$root = Split-Path -Parent $PSScriptRoot
$engine = Join-Path $root "engine"
$cache = Join-Path $root "target\engine-cache"
New-Item -ItemType Directory -Force -Path $cache | Out-Null

if ((Test-Path $engine) -and -not $Force) {
  Write-Host "engine/ existe déjà (utilisez -Force pour le reconstruire)."
  exit 0
}
if (Test-Path $engine) { Remove-Item -Recurse -Force $engine }
New-Item -ItemType Directory -Force -Path "$engine\hugin\bin", "$engine\hugin\share\hugin", "$engine\ffmpeg\bin", "$engine\onnxruntime", "$engine\LICENSES" | Out-Null

function Get-File([string[]]$Urls, [string]$Name, [scriptblock]$Valid = { $true }) {
  $dst = Join-Path $cache $Name
  if ((Test-Path $dst) -and -not (& $Valid $dst)) { Remove-Item -Force $dst }
  if (Test-Path $dst) { return $dst }
  foreach ($url in $Urls) {
    for ($i = 1; $i -le 3; $i++) {
      Write-Host "Téléchargement de $url"
      try {
        Invoke-WebRequest -Uri $url -OutFile "$dst.part" -UserAgent "PanoCraft-build" -MaximumRedirection 10
        if (& $Valid "$dst.part") {
          Move-Item -Force "$dst.part" $dst
          return $dst
        }
        Write-Host "  contenu inattendu (page de miroir ?), nouvel essai…"
      } catch {
        Write-Host "  échec : $($_.Exception.Message)"
      }
      Remove-Item -Force "$dst.part" -ErrorAction SilentlyContinue
      Start-Sleep -Seconds (3 * $i)
    }
  }
  throw "Téléchargement impossible : $Name"
}

# An MSI is an OLE compound file: D0 CF 11 E0 A1 B1 1A E1
$isMsi = {
  param($f)
  $b = [byte[]]::new(8)
  $fs = [System.IO.File]::OpenRead($f)
  try { [void]$fs.Read($b, 0, 8) } finally { $fs.Dispose() }
  ($b -join ',') -eq '208,207,17,224,161,177,26,225' -and (Get-Item $f).Length -gt 10MB
}
$isZip = {
  param($f)
  $b = [byte[]]::new(2)
  $fs = [System.IO.File]::OpenRead($f)
  try { [void]$fs.Read($b, 0, 2) } finally { $fs.Dispose() }
  $b[0] -eq 0x50 -and $b[1] -eq 0x4B
}

# ---------------------------------------------------------------------------
# Hugin (+ enblend, verdandi) from the official MSI, via an administrative install
$major = ($HuginVersion -split '\.')[0..1] -join '.'
$msiName = "Hugin-$HuginVersion-win64.msi"
$msiPath = "project/hugin/hugin/hugin-$major/$msiName"
$msi = Get-File @(
  "https://downloads.sourceforge.net/$msiPath",
  "https://master.dl.sourceforge.net/$msiPath",
  "https://sourceforge.net/projects/hugin/files/hugin/hugin-$major/$msiName/download"
) $msiName $isMsi
$extract = Join-Path $cache "hugin-$HuginVersion"
if (-not (Get-ChildItem -Path $extract -Recurse -Filter cpfind.exe -ErrorAction SilentlyContinue)) {
  if (Test-Path $extract) { Remove-Item -Recurse -Force $extract }
  Write-Host "Extraction du MSI de Hugin…"
  $log = Join-Path $cache "msiexec.log"
  $p = Start-Process msiexec.exe -ArgumentList @("/a", "`"$msi`"", "/qn", "TARGETDIR=`"$extract`"", "/L*v", "`"$log`"") -Wait -PassThru
  if ($p.ExitCode -ne 0) {
    if (Test-Path $log) { Get-Content $log -Tail 40 | Write-Host }
    throw "msiexec a échoué ($($p.ExitCode))"
  }
}
$cpfind = Get-ChildItem -Path $extract -Recurse -Filter cpfind.exe | Select-Object -First 1
if (-not $cpfind) { Get-ChildItem -Path $extract -Recurse -Depth 3 | Select-Object -First 40 | ForEach-Object { Write-Host "  $($_.FullName)" } }
if (-not $cpfind) { throw "cpfind.exe introuvable dans le MSI de Hugin" }
$hbin = $cpfind.DirectoryName
$tools = "pto_gen", "cpfind", "cpclean", "linefind", "autooptimiser", "pano_modify", "nona", "enblend", "enfuse", "verdandi", "checkpto", "pto_var", "pto_lensstack", "align_image_stack", "celeste_standalone"
foreach ($t in $tools) {
  $f = Join-Path $hbin "$t.exe"
  if (Test-Path $f) { Copy-Item $f "$engine\hugin\bin\" } elseif ($t -in "pto_gen", "cpfind", "cpclean", "linefind", "autooptimiser", "pano_modify", "nona", "enblend", "verdandi") { throw "$t.exe manquant" }
}
# every DLL next to the tools (Hugin's own libraries, vigra, exiv2, OpenEXR, the VC runtime…),
# except the GUI toolkit which the command line tools do not use
Get-ChildItem -Path $hbin -Filter *.dll | Where-Object { $_.Name -notmatch '^wx' } | Copy-Item -Destination "$engine\hugin\bin\"
# VC++ runtime files the MSI may keep elsewhere (merge modules)
Get-ChildItem -Path $extract -Recurse -Include vcruntime140*.dll, msvcp140*.dll, vcomp140.dll, concrt140.dll -ErrorAction SilentlyContinue |
  Where-Object { -not (Test-Path (Join-Path "$engine\hugin\bin" $_.Name)) } | Copy-Item -Destination "$engine\hugin\bin\"
$hdata = Get-ChildItem -Path $extract -Recurse -Filter celeste.model | Select-Object -First 1
if ($hdata) {
  Copy-Item -Recurse $hdata.DirectoryName "$engine\hugin\share\hugin\data"
}
New-Item -ItemType Directory -Force -Path "$engine\LICENSES\hugin" | Out-Null
Get-ChildItem -Path $extract -Recurse -Include COPYING*, LICENSE*, AUTHORS* -ErrorAction SilentlyContinue | Select-Object -First 12 |
  ForEach-Object { Copy-Item $_.FullName "$engine\LICENSES\hugin\$($_.Directory.Name)-$($_.Name).txt" -ErrorAction SilentlyContinue }
Set-Content -Path "$engine\LICENSES\hugin\SOURCE.txt" -Value "Hugin $HuginVersion (GPL-2.0-or-later) and enblend/enfuse (GPL-2.0-or-later).`r`nSource code: https://sourceforge.net/projects/hugin/files/hugin/hugin-$major/ and https://sourceforge.net/projects/enblend/"

# ---------------------------------------------------------------------------
# ffmpeg: Gyan's *stable* "essentials" build (the one winget installs). A widely
# distributed release has a known reputation; nightly builds (new binary every
# day) get blocked by antivirus software while the installer writes them.
$headers = @{ "User-Agent" = "PanoCraft-build" }
if ($env:GITHUB_TOKEN) { $headers["Authorization"] = "Bearer $env:GITHUB_TOKEN" }
$relUrl = if ($FfmpegVersion) { "https://api.github.com/repos/GyanD/codexffmpeg/releases/tags/$FfmpegVersion" } else { "https://api.github.com/repos/GyanD/codexffmpeg/releases/latest" }
$rel = Invoke-RestMethod -Uri $relUrl -Headers $headers
$asset = $rel.assets | Where-Object { $_.name -like "ffmpeg-*-essentials_build.zip" } | Select-Object -First 1
if (-not $asset) { throw "Archive ffmpeg essentials introuvable dans la version $($rel.tag_name)" }
Write-Host "ffmpeg : $($asset.name) (version stable $($rel.tag_name))"
$ffZip = Get-File @($asset.browser_download_url) $asset.name $isZip
$ffDir = Join-Path $cache "ffmpeg"
if (Test-Path $ffDir) { Remove-Item -Recurse -Force $ffDir }
Expand-Archive -Path $ffZip -DestinationPath $ffDir
$ffexe = Get-ChildItem -Path $ffDir -Recurse -Filter ffmpeg.exe | Select-Object -First 1
Copy-Item $ffexe.FullName "$engine\ffmpeg\bin\"
$ffl = Get-ChildItem -Path $ffDir -Recurse -Include LICENSE, LICENSE.txt | Select-Object -First 1
if ($ffl) { Copy-Item $ffl.FullName "$engine\LICENSES\ffmpeg-LICENSE.txt" }
Set-Content -Path "$engine\LICENSES\ffmpeg-SOURCE.txt" -Value "FFmpeg $($rel.tag_name) (GPL-3.0 'essentials' build by Gyan Doshi). Source: https://github.com/FFmpeg/FFmpeg , build: https://www.gyan.dev/ffmpeg/builds/ , https://github.com/GyanD/codexffmpeg"

# ---------------------------------------------------------------------------
# ONNX Runtime (DirectML) + DirectML, from NuGet
function Expand-Nupkg([string]$Id, [string]$Version) {
  $lower = $Id.ToLower()
  $pkg = Get-File @("https://api.nuget.org/v3-flatcontainer/$lower/$Version/$lower.$Version.nupkg") "$lower.$Version.zip" $isZip
  $dir = Join-Path $cache "$lower.$Version"
  if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  [System.IO.Compression.ZipFile]::ExtractToDirectory([string]$pkg, $dir)
  return $dir
}

# Finds `$File` in an extracted package under a folder matching `$Where` (e.g. win-x64).
function Find-InPackage([string]$Dir, [string]$File, [string]$Where) {
  $hit = Get-ChildItem -Path $Dir -Recurse -Filter $File | Where-Object { $_.FullName -match $Where } | Select-Object -First 1
  if (-not $hit) {
    Write-Host "Contenu de $Dir :"
    Get-ChildItem -Path $Dir -Recurse -File | Select-Object -First 60 | ForEach-Object { Write-Host "  $($_.FullName)" }
    throw "$File ($Where) introuvable dans $Dir"
  }
  return $hit.FullName
}

$ort = Expand-Nupkg "Microsoft.ML.OnnxRuntime.DirectML" $OnnxRuntimeVersion
Copy-Item (Find-InPackage $ort "onnxruntime.dll" "win-x64") "$engine\onnxruntime\"
Get-ChildItem -Path $ort -Include LICENSE*, ThirdPartyNotices* -Recurse | Select-Object -First 2 | ForEach-Object { Copy-Item $_.FullName "$engine\LICENSES\onnxruntime-$($_.Name).txt" }
$dml = Expand-Nupkg "Microsoft.AI.DirectML" $DirectMLVersion
Copy-Item (Find-InPackage $dml "DirectML.dll" "x64-win") "$engine\onnxruntime\"
Get-ChildItem -Path $dml -Include LICENSE*, ThirdPartyNotices* -Recurse | Select-Object -First 2 | ForEach-Object { Copy-Item $_.FullName "$engine\LICENSES\directml-$($_.Name).txt" }

Set-Content -Path "$engine\LICENSES\lama.txt" -Value "Edge completion model: LaMa (Resolution-robust Large Mask Inpainting), Apache-2.0, https://github.com/advimman/lama — ONNX export by Carve: https://huggingface.co/Carve/LaMa-ONNX (downloaded on first use)."

# ---------------------------------------------------------------------------
# smoke test: every tool must start
foreach ($t in "cpfind", "nona", "enblend", "verdandi", "autooptimiser") {
  $exe = Join-Path "$engine\hugin\bin" "$t.exe"
  $out = & $exe --help 2>&1 | Out-String
  if ($out -notmatch "(?i)usage|version|$t") { throw "$t.exe ne démarre pas :`n$out" }
}
& "$engine\ffmpeg\bin\ffmpeg.exe" -hide_banner -version | Select-Object -First 1

$size = (Get-ChildItem -Recurse $engine | Measure-Object -Property Length -Sum).Sum / 1MB
Write-Host ("Moteur prêt dans engine/ ({0:N0} Mo)" -f $size)
