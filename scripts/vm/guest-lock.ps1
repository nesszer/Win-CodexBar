<#
.SYNOPSIS
  Sets the rights on C:\dev before scripts/vm.sh setup installs anything. Runs as SYSTEM, sent
  through an HKLM registry key (never a file), so a guest user can't change it before it runs.
  Rerun-safe.

  C:\dev, C:\dev\sys (installer downloads) and C:\dev\tools (Node, on the machine PATH) get a
  new protected rights list: SYSTEM and Administrators full, Users read and run, owner
  Administrators. The whole list is replaced, so no earlier entry (Everyone, a user's own SID)
  survives, and the result is read back and checked. Nothing already inside sys or tools is
  trusted: both are moved aside, deleted without following links, and rebuilt empty on every run,
  so setup always reinstalls Node from its hash-checked zip. The user keeps write rights only on
  the checkout, C:\dev\cargo-target and C:\dev\tmp.
#>
$ErrorActionPreference = 'Stop'

$root = 'C:\dev'
$admins = 'S-1-5-32-544'
$system = 'S-1-5-18'
$users = 'S-1-5-32-545'
$reparse = [IO.FileAttributes]::ReparsePoint
# Users may read, list and run; any write, delete or rights bit is refused.
$userWriteBits = 0x2 -bor 0x4 -bor 0x10 -bor 0x40 -bor 0x100 -bor 0x10000 -bor 0x40000 -bor 0x80000
$sidType = [Security.Principal.SecurityIdentifier]

function Set-Rights([string]$Path, [string]$UserAce) {
    & icacls.exe $Path /setowner "*$admins" /Q | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "could not set the owner of $Path" }
    $item = Get-Item -Force -LiteralPath $Path
    $acl = $item.GetAccessControl('Access')
    $acl.SetSecurityDescriptorSddlForm("D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)$UserAce", 'Access')
    $item.SetAccessControl($acl)
}

function Assert-Locked([string]$Path) {
    $acl = Get-Acl -LiteralPath $Path
    if ($acl.GetOwner($sidType).Value -ne $admins) { throw "$Path owner is not Administrators" }
    if (-not $acl.AreAccessRulesProtected) { throw "$Path still inherits rights" }
    foreach ($rule in $acl.GetAccessRules($true, $true, $sidType)) {
        $sid = $rule.IdentityReference.Value
        if ($sid -in $system, $admins) { continue }
        if ($sid -eq $users -and $rule.AccessControlType -eq 'Allow' -and -not ([int]$rule.FileSystemRights -band $userWriteBits)) { continue }
        throw "$Path has an unexpected rights entry for $sid ($($rule.FileSystemRights))"
    }
}

# Renames a folder, file or link aside, then deletes it. rd /s removes a link itself and never
# follows it, so nothing outside C:\dev is touched even if a user adds links meanwhile.
function Remove-Aside([string]$Path) {
    $aside = "$Path.old-$(Get-Date -Format yyyyMMddHHmmssfff)"
    Rename-Item -LiteralPath $Path -NewName (Split-Path -Leaf $aside)
    $item = Get-Item -Force -LiteralPath $aside
    if ($item -is [IO.DirectoryInfo]) { & cmd.exe /d /c rd /s /q "$aside" } else { $item.Delete() }
    if (Test-Path -LiteralPath $aside) { Write-Output "could not fully delete $aside; delete it by hand" }
}

function Reset-Tree([string]$Path) {
    if (Test-Path -LiteralPath $Path) { Remove-Aside $Path }
    New-Item -ItemType Directory -Path $Path | Out-Null
    Set-Rights $Path '(A;OICI;0x1200a9;;;BU)'
    Assert-Locked $Path
}

function Open-Folder([string]$Path) {
    if ((Test-Path -LiteralPath $Path) -and ((Get-Item -Force -LiteralPath $Path).Attributes -band $reparse)) {
        throw "refusing ${Path}: it is a link"
    }
    New-Item -ItemType Directory -Force -Path $Path | Out-Null
    & icacls.exe $Path /grant "*${users}:(OI)(CI)M" /Q | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "could not open $Path to Users" }
}

if ((Test-Path -LiteralPath $root) -and ((Get-Item -Force -LiteralPath $root).Attributes -band $reparse)) {
    throw "refusing ${root}: it is a link"
}
New-Item -ItemType Directory -Force -Path $root | Out-Null
# C:\dev itself: Users may list it but not create, rename or delete what is in it.
Set-Rights $root '(A;;0x1200a9;;;BU)'
Assert-Locked $root
Reset-Tree (Join-Path $root 'sys')
Reset-Tree (Join-Path $root 'tools')
# The first layout ran setup from C:\dev\bin; nothing uses it now.
$bin = Join-Path $root 'bin'
if (Test-Path -LiteralPath $bin) { Remove-Aside $bin }
foreach ($open in 'tmp', 'cargo-target', 'Win-CodexBar') { Open-Folder (Join-Path $root $open) }
Write-Output 'locked C:\dev, C:\dev\sys and C:\dev\tools'
