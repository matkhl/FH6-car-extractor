# Install the local FH6 audio archive reader using the Forza Mod Tool v1.3.1.0 release source.
# Run once with PowerShell and a .NET SDK (8 or later). Conversion itself works offline.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$packageVersion = '1.3.1.0'
$commit = 'abd31dd35e08e7c9f85466bd5867354186386144'
$baseUri = "https://raw.githubusercontent.com/HTTPJXRDN/Forza-Mod-Tool/$commit/CondensedSource"
$inputs = [ordered]@{
    'Fh6ZipArchive.cs' = '6F847AFFA408B63F00EA862405C4B589D3E0CE4FF0679496DB201228D28880BC'
    'ForzaZip.cs' = '395583AC151339F5C6F6461C3F103EB83121E280B037D9C100385F7DB99BFA6A'
    'MotorsportLzxArchive.cs' = 'EF172663E0B1740FBF4D4F40E5BECBA516462B4AB04C7C0BD95119D3E4DFE2F0'
    'MotorsportTrackArchive.cs' = '98C1D340765551826D65D4A9B0F17EEE1404FF67EE9AA79A2CD75268121DC05B'
    'lib/FH6LocalCrypto.Runtime.dll' = '32BCE7A6F056BB630D50187C65A0AB745DED8D1CD98225C828C43F924910B711'
}
$appDir = [Environment]::GetFolderPath('LocalApplicationData')
$toolsDir = Join-Path $appDir 'fh6-car-extractor/tools/audio-extractor'
$destination = Join-Path $toolsDir $packageVersion
$exeName = if ([Environment]::OSVersion.Platform -eq 'Win32NT') { 'fh6-audio-extract.exe' } else { 'fh6-audio-extract' }
if (Test-Path -LiteralPath (Join-Path $destination $exeName) -PathType Leaf) {
    Write-Output "Audio extractor already installed in $destination"
    return
}
$sdk = & dotnet --version
if ($LASTEXITCODE -ne 0 -or $sdk -notmatch '^(\d+)\.' -or [int]$Matches[1] -lt 8) {
    throw 'Install .NET SDK 8 or later to build the audio extractor.'
}
$framework = "net$($Matches[1]).0"
New-Item -ItemType Directory -Force -Path $toolsDir | Out-Null
$buildDir = Join-Path $toolsDir ('.build-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $buildDir | Out-Null
try {
    foreach ($item in $inputs.GetEnumerator()) {
        $file = Join-Path $buildDir ([IO.Path]::GetFileName($item.Key))
        Invoke-WebRequest "$baseUri/$($item.Key)" -OutFile $file
        if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $item.Value) {
            throw "Unexpected SHA-256 for $($item.Key)."
        }
    }
    foreach ($name in 'Program.cs', 'helper.csproj') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot "audio-extractor/$name") -Destination $buildDir
    }
    $publish = Join-Path $buildDir 'publish'
    & dotnet publish (Join-Path $buildDir 'helper.csproj') "-p:AudioFramework=$framework" --output $publish -c Release --nologo
    if ($LASTEXITCODE -ne 0) { throw 'Audio extractor build failed.' }
    [IO.Directory]::Move($publish, $destination)
    Write-Output "Installed audio extractor in $destination"
} finally {
    $created = Get-Item -LiteralPath $buildDir
    if ($created.Parent.FullName -eq (Get-Item -LiteralPath $toolsDir).FullName -and $created.Name -match '^\.build-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $created.FullName -Recurse -Force
    }
}
