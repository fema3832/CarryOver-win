# Auto-Clean-Drivers.ps1 - mindent magatol letolt, de csak tiszta drivert telepit (admin + internet)
#  1) Lenovo: a gep tipusahoz tartozo hivatalos "SCCM driver pack" (csak INF driverek, nincs Vantage/app)
#  2) NVIDIA: legfrissebb DCH driver az NVIDIA API-bol, kicsomagolva es lecsupaszitva (GFE/telemetria nelkul)
#  3) Windows Update driver-telepitesek tiltasa (policy), hogy ne hozzon vissza szemetet
# FIGYELEM: Windowson nem tudtam tesztelni. Elobb VM-ben / visszaallitasi pont mellett probald ki.

$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$ProgressPreference = 'SilentlyContinue'
$work = 'C:\ProgramData\CleanDrivers'
$log  = 'C:\Windows\Temp\Auto-Clean-Drivers.log'
function Log($m) { "$(Get-Date -f 'HH:mm:ss') $m" | Tee-Object -FilePath $log -Append | Write-Host }

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrator')) {
    Write-Host 'Futtasd rendszergazdakent!' -ForegroundColor Red; exit 1
}
New-Item -ItemType Directory -Path $work -Force | Out-Null
for ($i = 0; $i -lt 30 -and -not (Test-Connection 1.1.1.1 -Count 1 -Quiet); $i++) { Start-Sleep 5 }

# --- 3) Windows Update ne telepitsen drivert / OEM szoftvert ---
$wu = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate'
New-Item $wu -Force | Out-Null
Set-ItemProperty $wu -Name ExcludeWUDriversInQualityUpdate -Value 1 -Type DWord
Log 'WU driver-frissitesek tiltva (policy).'

# --- 1) Lenovo SCCM driver pack ---
$cs = Get-CimInstance Win32_ComputerSystem
if ($cs.Manufacturer -match 'LENOVO') {
    try {
        $mt = $cs.Model.Substring(0, 4)                      # pl. 82JW -> gepatipus
        Log "Lenovo gep, tipus: $mt ($($cs.SystemFamily))"
        $raw = Invoke-RestMethod 'https://download.lenovo.com/cdrt/td/catalogv2.xml' -UseBasicParsing
        if ($raw -is [xml]) { $cat = $raw } else { $t = [string]$raw; [xml]$cat = $t.Substring($t.IndexOf('<')) }
        $model = $cat.ModelList.Model | Where-Object { @($_.Types.Type) -contains $mt } | Select-Object -First 1
        if (-not $model) { throw "Nincs $mt a Lenovo katalogusban." }
        $pack = $model.SCCM | Where-Object { $_.os -match '11' } | Sort-Object { $_.date } -Descending | Select-Object -First 1
        if (-not $pack) { throw 'Nincs Win11 SCCM pack ehhez a modellhez.' }
        $url = if ($pack.'#text') { $pack.'#text'.Trim() } else { $pack.InnerText.Trim() }
        Log "Pack: $($model.name) | $url"
        $exe = Join-Path $work 'lenovo_pack.exe'
        Invoke-WebRequest $url -OutFile $exe
        $dir = Join-Path $work 'Lenovo'
        Start-Process $exe -ArgumentList "/VERYSILENT /DIR=`"$dir`" /EXTRACT=YES" -Wait   # Inno Setup kicsomagolas, nem telepit
        pnputil /add-driver "$dir\*.inf" /subdirs /install | Out-File $log -Append
        Log 'Lenovo driverek telepitve.'
    } catch { Log "Lenovo hiba: $($_.Exception.Message)" }
}

# --- 2) NVIDIA ---
$gpu = Get-CimInstance Win32_VideoController | Where-Object { $_.Name -match 'NVIDIA' } | Select-Object -First 1
if ($gpu) {
    try {
        $name = ($gpu.Name -replace 'NVIDIA', '').Trim()
        Log "NVIDIA GPU: $name"
        # GPU neve -> psid/pfid (NVIDIA publikus lookup API)
        $api = 'https://www.nvidia.com/Download/API/lookupValueSearch.aspx'
        $psid = $null; $pfid = $null
        foreach ($s in (Invoke-RestMethod "$api`?TypeID=2&ParentID=1").LookupValueSearch.LookupValues.LookupValue) {
            $hit = (Invoke-RestMethod "$api`?TypeID=3&ParentID=$($s.Value)").LookupValueSearch.LookupValues.LookupValue |
                   Where-Object { ($_.Name -replace 'NVIDIA', '').Trim() -eq $name } | Select-Object -First 1
            if ($hit) { $psid = $s.Value; $pfid = $hit.Value; break }
        }
        if (-not $pfid) { throw "Nem talaltam '$name' az NVIDIA listaban." }

        $q = "https://gfwsl.geforce.com/services_toolkit/services/com/nvidia/services/AjaxDriverService.php?func=DriverManualLookup&psid=$psid&pfid=$pfid&osID=135&languageCode=1033&beta=0&isWHQL=1&dltype=-1&dch=1&upCRD=0&qnf=0&sort1=0&numberOfResults=1"
        $info = (Invoke-RestMethod $q).IDS[0].downloadInfo
        Log "Legfrissebb driver: $($info.Version)"
        $nv = Join-Path $work 'nvidia.exe'
        Invoke-WebRequest $info.DownloadURL -OutFile $nv

        # 7-Zip ideiglenesen (a vegen eltavolitjuk)
        $7z = "$env:ProgramFiles\7-Zip\7z.exe"; $installed7z = $false
        if (-not (Test-Path $7z)) {
            winget install --id 7zip.7zip --silent --accept-package-agreements --accept-source-agreements | Out-Null
            $installed7z = $true
        }
        $tmp = Join-Path $work 'nv_clean'
        Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
        & $7z x $nv "-o$tmp" -y | Out-Null

        # csak ezek maradnak: minden mas (GFExperience, NvTelemetry, ShadowPlay, PhysX, Update.Core...) torolve
        $keep = @('Display.Driver', 'NVI2', 'HDAudio', 'Display.Optimus')
        Get-ChildItem $tmp -Directory | Where-Object { $keep -notcontains $_.Name } | Remove-Item -Recurse -Force
        $cfg = Join-Path $tmp 'setup.cfg'
        (Get-Content $cfg) | Where-Object { $_ -notmatch 'EulaHtmlFile|FunctionalConsentFile|PrivacyPolicyFile' } | Set-Content $cfg

        Start-Process (Join-Path $tmp 'setup.exe') -ArgumentList '-s -noreboot -noeula -nofinish -clean' -Wait
        Get-Service 'NvTelemetryContainer' -ErrorAction SilentlyContinue | ForEach-Object { Stop-Service $_ -Force; Set-Service $_ -StartupType Disabled }
        Get-ScheduledTask -TaskName 'NvTm*', 'NvDriverUpdateCheck*', 'NvProfileUpdater*' -ErrorAction SilentlyContinue | Disable-ScheduledTask | Out-Null
        if ($installed7z) { winget uninstall --id 7zip.7zip --silent | Out-Null }
        Remove-Item $tmp, $nv -Recurse -Force -ErrorAction SilentlyContinue
        Log 'NVIDIA clean driver telepitve.'
    } catch { Log "NVIDIA hiba: $($_.Exception.Message)" }
} else { Log 'Nincs NVIDIA GPU, kihagyva.' }

Log 'Kesz. Inditsd ujra a gepet.'
