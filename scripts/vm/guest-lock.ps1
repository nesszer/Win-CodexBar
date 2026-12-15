<#
.SYNOPSIS
  Sets the rights on C:\dev before scripts/vm.sh setup installs anything. Runs as SYSTEM, sent
  through an HKLM registry key (never a file), so a guest user can't change it before it runs.
  Rerun-safe.

  C:\dev, C:\dev\sys (installer downloads) and C:\dev\tools (Node, on the machine PATH) get a
  new protected rights list: SYSTEM and Administrators full, Users read and run, owner
  Administrators. The whole list is replaced, so no earlier entry (Everyone, a user's own SID)
  survives, and the result is read back and checked. A locked folder that a non-admin owns
  anywhere inside, or that holds a link, is renamed to <name>.quarantine-<time> and rebuilt
  empty; nothing in it is deleted or followed. The user keeps write rights only on the checkout,
  C:\dev\cargo-target and C:\dev\tmp.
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

function Test-AdminOwned([IO.FileSystemInfo]$Item) {
    try { $Item.GetAccessControl('Owner').GetOwner($sidType).Value -in $system, $admins } catch { $false }
}

# True when no item inside is a link or owned by a non-admin. Never descends into a link.
function Test-Clean([IO.DirectoryInfo]$Dir) {
    if (($Dir.Attributes -band $reparse) -or -not (Test-AdminOwned $Dir)) { return $false }
    try { $children = @($Dir.EnumerateFileSystemInfos()) } catch { return $false }
    foreach ($child in $children) {
        if (($child.Attributes -band $reparse) -or -not (Test-AdminOwned $child)) { return $false }
        if ($child -is [IO.DirectoryInfo] -and -not (Test-Clean $child)) { return $false }
    }
    $true
}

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

function Lock-Tree([string]$Path) {
    if (Test-Path -LiteralPath $Path) {
        $dir = Get-Item -Force -LiteralPath $Path
        # Lock first, check second: once the rights are replaced no user can add to the folder
        # while it is checked. A link or a file in place of the folder is moved aside unlocked.
        if ($dir -is [IO.DirectoryInfo] -and -not ($dir.Attributes -band $reparse)) {
            Set-Rights $Path '(A;OICI;0x1200a9;;;BU)'
            $dir = Get-Item -Force -LiteralPath $Path
        }
        if (-not ($dir -is [IO.DirectoryInfo]) -or -not (Test-Clean $dir)) {
            $aside = "$Path.quarantine-$(Get-Date -Format yyyyMMddHHmmss)"
            Rename-Item -LiteralPath $Path -NewName (Split-Path -Leaf $aside)
            Write-Output "moved $Path aside to $aside (a non-admin owned or linked something inside)"
        }
    }
    New-Item -ItemType Directory -Force -Path $Path | Out-Null
    Set-Rights $Path '(A;OICI;0x1200a9;;;BU)'
    # Everything inside is admin-owned and link-free here, so a reset can't reach outside.
    if (Get-ChildItem -Force -LiteralPath $Path) {
        & icacls.exe (Join-Path $Path '*') /reset /T /C /Q | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "could not reset rights under $Path" }
    }
    Assert-Locked $Path
    # A child folder with its own protected user grant kept it until the reset, so check the
    # whole tree again now that nothing inside is user-writable.
    if (-not (Test-Clean (Get-Item -Force -LiteralPath $Path))) {
        throw "something non-admin or a link appeared in $Path while it was being locked; rerun setup to move it aside"
    }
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
Lock-Tree (Join-Path $root 'sys')
Lock-Tree (Join-Path $root 'tools')
# The first layout ran setup from C:\dev\bin; nothing uses it now.
$bin = Join-Path $root 'bin'
if (Test-Path -LiteralPath $bin) {
    $item = Get-Item -Force -LiteralPath $bin
    if ($item -is [IO.DirectoryInfo] -and (Test-Clean $item)) { Remove-Item -Recurse -Force -LiteralPath $bin }
    else { Rename-Item -LiteralPath $bin -NewName "bin.quarantine-$(Get-Date -Format yyyyMMddHHmmss)" }
}
foreach ($open in 'tmp', 'cargo-target', 'Win-CodexBar') { Open-Folder (Join-Path $root $open) }
Write-Output 'locked C:\dev, C:\dev\sys and C:\dev\tools'
