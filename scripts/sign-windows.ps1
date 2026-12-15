#Requires -Version 5.1
<#
.SYNOPSIS
Signs a Windows executable or DLL with the JianPi code-signing certificate.

.DESCRIPTION
Invoked by Tauri (bundle.windows.signCommand) for each binary it packages, and usable
directly against release artifacts. Uses JIANPI_SIGN_THUMBPRINT when set; otherwise falls
back to the local development certificate "CN=JianPi Local Signing" in CurrentUser\My.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$FilePath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$script:DevCertificateSubject = 'CN=JianPi Local Signing'
$script:CodeSigningEkuOid = '1.3.6.1.5.5.7.3.3'

function Get-CertificateCodeSigningOids {
    param([Parameter(Mandatory = $true)]$Certificate)

    $oids = @()
    foreach ($extension in $Certificate.Extensions) {
        if ($extension -is [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]) {
            foreach ($oid in $extension.EnhancedKeyUsages) { $oids += $oid.Value }
        }
    }
    return $oids
}

function Get-CodeSigningStoreCertificates {
    param(
        [Parameter(Mandatory = $true)]
        [ValidateSet('CurrentUser', 'LocalMachine')]
        [string]$StoreLocation
    )

    # Use X509Store directly: the Cert: provider is not always loaded in bundler subprocesses.
    $location = if ($StoreLocation -eq 'LocalMachine') {
        [System.Security.Cryptography.X509Certificates.StoreLocation]::LocalMachine
    } else {
        [System.Security.Cryptography.X509Certificates.StoreLocation]::CurrentUser
    }
    $store = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', $location)
    $store.Open([System.Security.Cryptography.X509Certificates.OpenFlags]::ReadOnly)
    try {
        return @($store.Certificates)
    } finally {
        $store.Close()
    }
}

function Test-CodeSigningCertificate {
    param([Parameter(Mandatory = $true)]$Certificate)

    if (-not $Certificate.HasPrivateKey) { return $false }
    $oids = @(Get-CertificateCodeSigningOids $Certificate)
    if ($oids -notcontains $script:CodeSigningEkuOid) { return $false }
    $now = Get-Date
    if ($Certificate.NotBefore -gt $now -or $Certificate.NotAfter -le $now) { return $false }
    return $true
}

function Find-CodeSigningCertificate {
    $requested = $env:JIANPI_SIGN_THUMBPRINT
    if (-not [string]::IsNullOrWhiteSpace($requested)) {
        $thumbprint = ($requested -replace '\s', '').ToUpperInvariant()
        foreach ($location in @('CurrentUser', 'LocalMachine')) {
            $found = @(Get-CodeSigningStoreCertificates -StoreLocation $location |
                Where-Object { $_.Thumbprint -eq $thumbprint })
            if ($found.Count -gt 0) {
                if (-not (Test-CodeSigningCertificate $found[0])) {
                    throw "Certificate $thumbprint cannot sign code (needs a valid codeSigning EKU and a private key)."
                }
                return $found[0]
            }
        }
        throw "No certificate with thumbprint $thumbprint was found in CurrentUser\My or LocalMachine\My."
    }

    $local = @(Get-CodeSigningStoreCertificates -StoreLocation 'CurrentUser' |
        Where-Object {
            $_.Subject -eq $script:DevCertificateSubject -and (Test-CodeSigningCertificate $_)
        } |
        Sort-Object NotAfter -Descending)
    if ($local.Count -eq 0) {
        throw 'No JianPi code-signing certificate found. Run scripts/new-jianpi-dev-cert.ps1 for a local build, or install a trusted certificate and set JIANPI_SIGN_THUMBPRINT.'
    }
    return $local[0]
}

function Find-SignTool {
    foreach ($name in @('JIANPI_SIGNTOOL_PATH', 'TAURI_WINDOWS_SIGNTOOL_PATH')) {
        $override = [Environment]::GetEnvironmentVariable($name)
        if (-not [string]::IsNullOrWhiteSpace($override) -and (Test-Path -LiteralPath $override -PathType Leaf)) {
            return $override
        }
    }

    $command = Get-Command -Name 'signtool.exe' -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($null -ne $command) { return $command.Source }

    $kitsRoot = $null
    try {
        $rootKey = Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' -Name 'KitsRoot10' -ErrorAction Stop
        $kitsRoot = $rootKey.KitsRoot10
    } catch {
        $kitsRoot = $null
    }
    if (-not [string]::IsNullOrWhiteSpace($kitsRoot)) {
        $binRoot = Join-Path $kitsRoot 'bin'
        if (Test-Path -LiteralPath $binRoot -PathType Container) {
            $versions = @(Get-ChildItem -LiteralPath $binRoot -Directory | Sort-Object Name -Descending)
            foreach ($version in $versions) {
                foreach ($arch in @('x64', 'x86')) {
                    $candidate = Join-Path $version.FullName (Join-Path $arch 'signtool.exe')
                    if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
                }
            }
        }
    }
    throw 'signtool.exe was not found. Install the Windows SDK or set JIANPI_SIGNTOOL_PATH.'
}

try {
    if (-not (Test-Path -LiteralPath $FilePath -PathType Leaf)) {
        throw "File not found: $FilePath"
    }
    $resolvedFile = (Resolve-Path -LiteralPath $FilePath).ProviderPath
    $certificate = Find-CodeSigningCertificate
    $signtool = Find-SignTool

    $arguments = @('sign', '/fd', 'SHA256', '/sha1', $certificate.Thumbprint, '/d', 'JianPi')
    $timestampUrl = $env:JIANPI_SIGN_TIMESTAMP_URL
    $isSelfSigned = $certificate.Subject -eq $certificate.Issuer
    if ([string]::IsNullOrWhiteSpace($timestampUrl) -and -not $isSelfSigned) {
        $timestampUrl = 'http://timestamp.digicert.com'
    }
    if (-not [string]::IsNullOrWhiteSpace($timestampUrl)) {
        $arguments += @('/tr', $timestampUrl, '/td', 'SHA256')
    }
    $arguments += $resolvedFile

    & $signtool @arguments
    if ($LASTEXITCODE -ne 0) {
        throw "signtool.exe failed with exit code $LASTEXITCODE for $resolvedFile"
    }
    if ($isSelfSigned) {
        Write-Host "Signed $resolvedFile with the local JianPi development certificate (not publicly trusted)."
    } else {
        Write-Host "Signed $resolvedFile with $($certificate.Subject)."
    }
    exit 0
} catch {
    Write-Error $_.Exception.Message
    exit 1
}
