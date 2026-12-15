#Requires -Version 5.1
<#
.SYNOPSIS
Creates the local, self-signed JianPi code-signing certificate used for development builds.

.DESCRIPTION
The certificate and its non-exportable private key live in CurrentUser\My. It is not trusted
by Windows and must not be used as a substitute for a CA-issued release certificate.
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$subject = 'CN=JianPi Local Signing'
$codeSigningEku = '1.3.6.1.5.5.7.3.3'

try {
    $now = Get-Date
    $existing = @(Get-ChildItem -Path 'Cert:\CurrentUser\My' |
        Where-Object {
            $_.Subject -eq $subject -and
            $_.HasPrivateKey -and
            (@($_.EnhancedKeyUsageList | ForEach-Object { $_.ObjectId }) -contains $codeSigningEku) -and
            $_.NotBefore -lt $now -and
            $_.NotAfter -gt $now
        } |
        Sort-Object NotAfter -Descending |
        Select-Object -First 1)

    if ($existing.Count -gt 0) {
        Write-Host "Reusing the existing local JianPi code-signing certificate: $($existing[0].Thumbprint)"
    } else {
        $certificate = New-SelfSignedCertificate `
            -Type CodeSigningCert `
            -Subject $subject `
            -FriendlyName 'JianPi Local Code Signing' `
            -CertStoreLocation 'Cert:\CurrentUser\My' `
            -KeyAlgorithm RSA `
            -KeyLength 3072 `
            -HashAlgorithm SHA256 `
            -KeyExportPolicy NonExportable `
            -NotBefore $now.AddDays(-1) `
            -NotAfter $now.AddYears(3)
        Write-Host "Created a local, self-signed code-signing certificate in Cert:\CurrentUser\My: $($certificate.Thumbprint)"
    }
    Write-Host 'The private key is non-exportable and was not written to the repository.'
    Write-Host 'Windows will not trust this certificate on other machines. Use a CA-issued certificate for distribution.'
    exit 0
} catch {
    Write-Error $_.Exception.Message
    exit 1
}
